# Session tasks

Load `TasksExtension` with `felan_extension::Runner::load`. It registers `TaskCreate`, `TaskUpdate`, `TaskList` and `TaskGet` in that order. The `tasks` command opens a portable view. The first `session_start` also registers `ctrl+shift+t`. The host supplies the session ID through `HostActions::context`, the UI through `Binding::ui` and the status sink through `ExtensionContext`.

`TaskStore::new` takes the host's `Arc<dyn AgentRuntime>`. Root and child sessions share a queue and subscriptions when their runtime kind and session storage root match. Each operation reads `tasks/state.json` through `AgentRuntime::storage`. Mutations validate the full graph before writing, notify subscribers after the write and publish the full records through `AgentRuntimeTasks::changed`. Start and tree hooks also publish a compact snapshot. `close` removes a store's subscriptions. It does not remove the root's task file.

`graph::TaskState` owns ordered JSON records. Create, restore and update use different property insertion orders in TypeScript. Reconstructing every record from a fixed Rust struct before writing would change the bytes. The graph functions take camel-case input keys. The registered tools take the snake-case names in their schemas. Graph and tool errors return the original message as a string.

`data` builds and verifies summary and selected-detail pages. `detail` handles chunked field and relationship records. `view` renders the current page and validates its actions. `ui::show` checks the current graph revision again before a mutation. Changing element kind closes the old handle. Shutdown cancels open views and waits for actions that already reached storage.

## Verification

Run `node rust/crates/felan-ext-tasks/tests/generate.mjs` at the repository root to check the fixtures. Add `--write` to regenerate them from the built TypeScript package. The script sets disposable home and agent directories before importing the package. It does not start a daemon or a client.

The generator records registration metadata and control definitions, graph transitions, errors, presentation bytes and file contents. For the file comparison it supplies a fixed random ID and advances the clock between operations. `stored_file_bytes` checks the bytes after every write, including property order, indentation and the final newline. The large-graph and long-document comparisons use SHA-256 digests of the TypeScript JSON rather than checking in megabytes of text. The Rust suite also reads the four actual model declarations from `s01`, the two tool message results from `s08`, and the 51 recorded parser cases under `rust/units/data`.

Run `cargo-fmt fmt -p felan-ext-tasks`, `cargo-clippy clippy -p felan-ext-tasks --all-targets -- -D warnings` and `cargo test -p felan-ext-tasks` from `rust/`. The recorded comparisons do not require Node. The live fixture check prints a skip reason if Node or the built workspace packages are unavailable. Tests using `LocalRuntimeStorage` run on Unix.

## Compatibility limits

- The host validates tool parameters against the registered schemas. The low-level Rust APIs use JSON values and string errors. They do not expose JavaScript exception classes, stacks or `TaskGraphError.code` as a separate field. Runtime task notifications use the host's typed `AgentRuntimeTask`, whose field order differs from the stored task. The graph preserves a TypeScript parser quirk that accepts a singleton array containing a status string in a corrupt file. The typed notification carries the corresponding status enum instead of the array.
- Rust uses Unicode strings. `felan-json` cannot parse lone UTF-16 surrogates or numbers outside the finite double range. The compact line formatter counts UTF-16 units like TypeScript, but uses the replacement character when truncation would leave a lone surrogate. Invalid nonempty JSON inside a detail chunk can have a different parser diagnostic than V8.
- Sorting uses ICU default collation. Search uses Unicode lowercase. The comparisons assume the reference host's default English locale. A host with locale-specific case or collation rules can differ for titles or for non-ISO strings supplied as timestamps.
- The comparison covers the extension through `Runner` and runtime storage. It does not run a daemon. The daemon composition must load the extension and the integration owner must refresh the workspace lockfile.

## TypeScript test mapping

Each row names the TypeScript case and the Rust test that covers it. The npm manifest assertions map to Cargo package metadata and the original license and notice. npm export maps and publish settings do not apply to a compiled Rust crate.

### `detail-data.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| pages semantic fields and relationships without losing Unicode or multiline content | `escaped_markdown_large_details_and_bad_chunks` |
| rejects malformed detail records and missing chunks | `escaped_markdown_large_details_and_bad_chunks` |

### `graph.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| derives readiness from hard prerequisites and unblocks after verified completion | `graph_and_presentation_trace` |
| rejects self-links, unknown dependencies, and cycles | `graph_and_presentation_trace` |
| allows parallel owners while limiting each session to one active task | `graph_and_presentation_trace` |
| requires explicit stale-claim recovery to change another session's active task | `graph_and_presentation_trace` |
| keeps completed prerequisites stable while a dependent is active | `graph_and_presentation_trace` |
| records explicit blockers, releases ownership, and supports resuming work | `graph_and_presentation_trace` |
| requires claims, results, and blocked reasons for lifecycle transitions | `graph_and_presentation_trace` |
| validates persisted state before accepting it | `graph_and_presentation_trace` |

### `package.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| has public package metadata and source attribution | `package_metadata_and_attribution` |

### `portable-ui.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| shows complete task rows and filters, pages, opens details, and navigates back without native UI | `portable_view_navigation_bytes` |
| exposes explicit create/update fields and preserves claim, dependency, and completion rules | `validation_mutation_dependency_and_ownership` |
| publishes only unfinished prerequisites as waiting-on data and refreshes after completion | `subscribed_refresh_and_unannounced_revision` |
| does not override another owner without an explicit force field | `validation_mutation_dependency_and_ownership` |
| refreshes subscribed state and rejects old revisions, hidden rows, and malformed fields | `validation_mutation_dependency_and_ownership`, `subscribed_refresh_and_unannounced_revision` |
| revalidates the snapshot even when no subscription notification was delivered | `subscribed_refresh_and_unannounced_revision` |
| rejects cancelled mutations before dispatch and closes/drains on lifetime cancellation | `cancellation_before_and_after_dispatch` |
| drains already-dispatched mutations without falsely reporting rollback on cancellation | `cancellation_before_and_after_dispatch` |
| escapes hostile Markdown and pages all detail content instead of truncating | `escaped_markdown_large_details_and_bad_chunks` |
| publishes complete detail data and graph layers, with graph/list navigation | `portable_view_navigation_bytes`, `publications_and_detail_records` |

### `presentation.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| shows dependency titles, availability, and both relationship directions | `graph_and_presentation_trace` |
| shows completed prerequisites as ready dependency context | `graph_and_presentation_trace` |

### `store.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| persists state and restores it through another runtime instance | `store_reopen_concurrent_claim_and_close` |
| serializes claims across stores sharing one root session | `store_reopen_concurrent_claim_and_close` |
| publishes mutations to every extension instance using the shared store | `store_reopen_concurrent_claim_and_close` |
| publishes full task records without undefined fields after successful mutations | `full_publications_and_listener_failure` |
| does not report a persisted mutation as failed when a listener throws | `full_publications_and_listener_failure` |
| removes its listeners when closed | `store_reopen_concurrent_claim_and_close` |

### `view.test.ts`

| TypeScript case | Rust test |
| --- | --- |
| transfers a maximum graph and selected details without sending every heavy field | `maximum_publication_and_malformed_frames` |
| waits for a coherent publication and rejects duplicated or foreign pages | `maximum_publication_and_malformed_frames` |
| rejects cycles, invalid ownership and details for a different task | `maximum_publication_and_malformed_frames` |
| validates navigation and rejects oversized or malformed frames | `recorded_navigation_parsers`, `maximum_publication_and_malformed_frames` |
