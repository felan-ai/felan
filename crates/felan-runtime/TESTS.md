# Host runtime compatibility

`tests/parity.rs` runs each scenario against separate temporary workspaces. `tests/reference.mjs` imports the built host adapter and logger directly. It does not import a Felan client or start a daemon. The comparison normalizes fixture roots and compares the JSON with `felan-json`. The file identity test reads the same file from both implementations so it can compare the identity and timestamps without normalization.

## Test map

The numbers in the table are test declaration lines in `packages/agent-core/test/host-agent-runtime.test.ts`. Parameterized tests have one entry per declaration.

| TypeScript lines | Rust test |
| --- | --- |
| 21, 40, 388 | `scoped_storage_contains_lexical_and_symlink_paths` |
| 59, 75, 83, 437, 651, 668 | `host_metadata_environment_classifier_and_scopes` |
| 95, 300, 327 | `workspace_root_and_host_path_access` |
| 101, 119, 163, 587, 600, 616, 637, 948 | `exec_literal_argv_nonzero_shell_selection_and_cancellation` |
| 131, 145, 210, 220, 233, 244, 257, 266 | `combined_capture_limits_and_utf8_suffixes` |
| 172, 186 | `shell_selection_capture_overflow_and_file_metadata` |
| 277 | `process::tests::falls_back_to_the_child_when_group_termination_is_not_permitted` |
| 456, 564, 574 | `binary_io_bounded_reads_and_exclusive_creation` |
| 474, 508, 529, 553 | `listing_bounds_depth_ignore_newlines_directories_and_utf16_order` |
| 674, 692, 784, 806, 888, 909 | `persistent_shell_and_literal_stdio_poll_input_drain_and_termination` |
| 708, 748 | `discards_late_descendant_output_without_closing_pipes_and_escalates` |
| 819 | `runtime_files_move_nofollow_snapshot_conditional_append_and_private_directory` |
| 831, 852, 865, 926, 941 | `real_pty_io_unicode_ctrl_c_and_cwd_containment` |

- `runtime-files.test.ts`, lines 18, 32, 47 and 55: `runtime_files_move_nofollow_snapshot_conditional_append_and_private_directory`.
- `logger.test.ts`, lines 12, 23 and 59: `host_metadata_environment_classifier_and_scopes`. This compares serialized records, including child bindings, omitted messages, log levels and failed destinations. The Rust API accepts JSON fields. JavaScript functions and `undefined` values cannot appear in them.
- `pty-transport.test.ts`, lines 9 and 20: `retains_complete_output_and_closes_close_on_exec_slave_descriptors` in `tests/linux_pty.rs`. It compares sequential and concurrent output, exit codes, retained slave descriptors and close-on-exec flags with the TypeScript implementation on Linux.
- `pty-lease.test.ts`, lines 40, 55 and 85: the Linux transport test covers descriptor ownership across process exit and repeated disposal using real terminals. It does not mock `openSync`, `fstatSync`, `closeSync`, event subscriptions or the private node-pty `_pty` property. The injected-failure cases at lines 72, 99, 111, 126 and 137 have no one-to-one Rust tests. The Rust adapter validates the slave before spawning the child. Failure cannot require terminating an already spawned child at this step. Close errors after normal completion are saved for disposal.
- `windows-host-runtime.test.ts` tests Windows-specific behavior. It is not part of the Unix adapter.

`tests/signal-fallback.json` records the group and child signal destinations, by sign, for `reference.mjs` operation `signalFallback`. The Rust unit test uses the recorded result and an injected permission error. It sends no signals.

## API and platform differences

- The host source in this checkout does not call Pi's `getShellConfig`. On Unix its default `shell` executes `/bin/sh -c`. Its persistent shell and PTY default to `$SHELL` or `/bin/sh`, with login enabled. An explicit POSIX shell uses the host's cached probe. The separate `get_shell_config` function implements Pi's Unix Bash selection for callers that need it.
- Rust uses owned host metadata and borrowed accessors. Storage scope is an enum, with `StorageScope::default()` selecting the session. Use `Default::default()` for omitted options. Byte bounds are unsigned integers. Negative, fractional and nonnumeric JavaScript limits cannot be constructed. Oversize integer limits can and are tested. The `maxBuffer` ceiling is the 64-bit Node 22 limit.
- The logger accepts explicit fields and an optional message. A destination that returns a future can use `async_logger_destination` with a Tokio runtime handle. Classifier state is JSON; the questions and answers are typed. The host does not supply a classifier by default.
- Await process lifecycle methods. Rust futures do not start until polled. After an exec child starts, its collector continues if the caller drops the future. The host preserves the original 500 ms shell drain window, the 8 MiB rolling process buffer and the distinction between `maxOutputBytes` and `maxBuffer`. Output from concurrently ready stdout and stderr is not ordered across the two pipes.
- The PTY adapter uses `portable-pty` and `/usr/bin/env`. The latter restores the shell's `HOME` after terminal setup. This prevents a disappeared working directory from making `portable-pty` run the command in the user's home. An unavailable shell or cwd returns the observed macOS exit code and empty buffer, with no PID. Node can expose a PID for that failed child. Other PTY startup failures come from the Rust backend. The Rust adapter drains queued output before reporting exit; it does not reproduce node-pty's native event schedule.
- Unix filesystem errors have an errno code when the OS supplies one. Common Node error strings are compared. Unusual system failures can carry Rust or OS diagnostics rather than Node's text. Rust uses `Path` for native filenames; parity for non-UTF-8 names is not established.
- File path checks follow the original lexical and symlink rules. They do not isolate commands from the host or make multi-step path checks atomic against concurrent filesystem changes.
- There is no Windows host implementation. The non-Unix constructor returns the original POSIX-shell-unavailable message. Windows pipes, shell discovery, Git Bash, taskkill, file replacement retries and PTY input conversion are not ported.
