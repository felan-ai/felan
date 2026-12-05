# RTK runtime test map

`runtime-record.mjs` runs the built TypeScript extension against an in-memory runtime. `runtime-cases.json` is its output. `runtime_replay/mod.rs` replays the cases with an in-memory Rust runtime. Neither runtime starts a subprocess. The recorder fixes the clock and replaces the install filename's random UUID with `<uuid>`. The replay checks that Rust supplies timestamps and a valid install UUID before comparing the normalized values. Gain manifest text is compared byte for byte with the clock fixed.

| TypeScript test | Rust replay |
| --- | --- |
| `runtime-path.test.ts`: joins POSIX and Windows runtime roots without controller-OS reinterpretation | `runtime_path_matches_node`, cases 1 to 3 |
| `runtime-path.test.ts`: normalizes and compares Windows paths case-insensitively | `runtime_path_matches_node`, cases 4 and 5 |
| `runtime-path.test.ts`: normalizes POSIX traversal without escaping the root | `runtime_path_matches_node`, case 6 |
| `command-rewriter.test.ts`: delegates the complete command to rtk rewrite | `rewrite_decisions_match_node`, case 1 |
| `command-rewriter.test.ts`: qualifies rewrites from a managed RTK executable that is not on PATH | `rewrite_decisions_match_node`, cases 2 to 6 |
| `command-rewriter.test.ts`: does not probe empty or already-RTK commands | `rewrite_decisions_match_node`, cases 7 to 9 |
| `command-rewriter.test.ts`: preserves RTK denial and unexpected-exit diagnostics | `rewrite_decisions_match_node`, cases 11 and 12 |
| `command-rewriter.test.ts`: checks availability through the same runtime | `runtime_inspection_matches_node`, cases 1 to 3 |
| `rtk-gain.test.ts`: reuses one database per model and safely wraps rewrites | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: quotes apostrophes in the database path | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: does not attempt POSIX capture on Windows runtimes | `gain_creation_and_quoting_match_node` |
| `rtk-gain.test.ts`: reads only the session database with bounded literal argv and leaves cleanup explicit | `gain_reads_and_explicit_cleanup_match_node`, case 1 |
| `rtk-gain.test.ts`: discovers persisted valid segments and removes malformed or orphaned entries | `gain_discovery_and_pruning_match_node` |
| `rtk-gain.test.ts`: rejects malformed or inconsistent summaries | `gain_summary_validation_matches_node`, cases 1 to 8 |
| `rtk-gain.test.ts`: fails open and cleans up when gain execution fails or is truncated | `gain_reads_and_explicit_cleanup_match_node`, cases 2 to 4 |
| `rtk-gain.test.ts`: prunes stale capture files without touching recent or unrelated entries | `gain_discovery_and_pruning_match_node` |
| `installer.test.ts`: uses runtime-portable managed executable paths | `installer_paths_and_refusals_match_node` |
| `installer.test.ts`: runs the reviewed official installer with a pinned version and agent-storage destination | `installer_verifies_digest_and_version_and_delegates_cancellation`. This Rust-only test substitutes a fixture digest and checks the downloaded bytes with real SHA-256. It does not execute the installer. |
| `installer.test.ts`: refuses changed installer content and unsupported Windows runtimes | `installer_paths_and_refusals_match_node` |

The rewrite replay compares the extension's projected result and the exact exec calls. `Ok(None)` covers the original's `empty`, `already_rtk` and `no_match` cases when there is no warning. The replay does not compare the underlying helper's reason or exit code as separate return fields.

Rust-only tests also cover savings reporting and retention when a report fails, wrong installed version, the installer size limit, cancellation through `ExecOptions`, recovery retention, and cleanup after a partial recovery write.
