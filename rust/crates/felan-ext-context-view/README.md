# Context view

`ContextViewExtension` registers `/context` and the `before_agent_start`, `context_with_system` and `session_shutdown` hooks. It does not register tools, shortcuts, config fields, services, capabilities or additions to the model prompt.

`/context` estimates tokens by dividing each text length in UTF-16 code units by four and rounding up. The report separates the system prompt, tools, extensions, project instructions, skills, memory and messages. The session projection selects the history to count. The model or usage service supplies the window size. The command displays the estimate rather than substituting the provider's billed token count. The portable document includes all detail rows. The command stays active until its document closes. Shutdown cancels and waits for active presentations.

## Verification

Run `node tests/generate.mjs` in this directory to check the fixtures. Add `--write` to regenerate them. The generator loads the built TypeScript package in an isolated home. It calls registered hooks and `/context`, captures reports via the package's presentation interface, and exercises its portable UI host. It does not start a client or daemon.

`report::tests::original_reports` checks the collected JSON for four cases. They cover empty history, skill visibility, the XML and Markdown project sections, source labels, scoped project instructions, memory and ordinary tool calls, compaction, and fallback window sizes. `recorded_registrations_and_shutdown` loads the Rust extension, verifies the command and hooks, dispatches all three hooks and calls the command after shutdown. `typescript_oracle_is_current` compares the checked-in records with another run of the generator.

## Test map

`package.test.ts` checks public npm metadata and source attribution. `package_attribution` checks the original notice and license. `recorded_registrations_and_shutdown` checks the public extension name. The Cargo manifest sets the Rust package's metadata. Node engine constraints, npm publishing and Pi peer dependencies do not apply to a Rust crate.

`ui::tests::original_documents_actions_and_lifetime` replays each case in `ui.json`. It compares the ordered document JSON, the number of close calls and the errors. The rows correspond to `ui.test.ts` as follows:

| TypeScript test | Recorded cases |
| --- | --- |
| Emits every category, memory measurement and detail row | `full` |
| Escapes labels | `labels` |
| Retains unknown windows and percentages | `unknown` |
| Formats usage with the released precision | `precision`, `large-tokens` |
| Rejects oversized and incomplete reports before presentation | `oversized`, `partial` |
| Closes a late presentation after abort and waits for close | `abort-late` |
| Rejects stale close actions | `stale` |
| Reports unavailable common UI | `unavailable` |

`pre-abort` and `close-error` also check errors at both ends of a presentation. The Rust test uses cancellation tokens and channels for ordering rather than wall-clock waits.

## Not ported

The TypeScript code has a fallback for older session managers without `buildSessionProjection`. Every Rust transcript provides `build_session_projection`, so the Rust command always uses the projection. No registered command or hook is omitted.

## Differences

The Rust host supplies one `RegisteredTool::source` string rather than a Pi `SourceInfo` object. The command treats a scoped package name as an inline extension, recognizes synthetic built-in and SDK paths, and otherwise uses the source path. A host that needs distinct `baseDir`, `source` and `path` values for a tool cannot supply all three through this contract. The report compares tool definitions and message parts as JSON data. Rust JSON cannot contain JavaScript functions or cyclic object references.
