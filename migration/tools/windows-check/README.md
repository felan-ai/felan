# Windows type check

Run this from the worktree root on a machine with Docker. The build uses a Linux ARM64 container with Rust 1.100.0 and MinGW-w64. Cargo checks one package at a time for `x86_64-pc-windows-gnu` in dependency order. Each Cargo invocation uses two build jobs.

```sh
FELAN_WINDOWS_CHECK_WIP='felan-tui felan-models-mistral felan-cli' \
    bash migration/tools/windows-check/run.sh > /tmp/felan-windows-check.log 2>&1
```

Remove `FELAN_WINDOWS_CHECK_WIP` once these crates are complete. A named crate still gets checked. The tool calls an error unfinished only if a native Linux check shows the same diagnostic in that crate on the same snapshot. A dependency error or an error that only appears on Windows remains a failure.

To build and run the unit-test executables for the crates that passed `cargo check`, add `--wine`. This uses Wine 10 in an emulated Linux AMD64 container. It does not run integration tests, examples or doctests. A Wine result is not a native Windows result.

```sh
FELAN_WINDOWS_CHECK_WIP='felan-tui felan-models-mistral felan-cli' \
    bash migration/tools/windows-check/run.sh --wine > /tmp/felan-windows-wine.log 2>&1
```

The tool mounts the worktree read-only once. It copies tracked and non-ignored files at the repository root and the app and package files referenced by Rust includes. It checks the copy with the lockfile as copied. The log gives the commit, worktree status and file digests. It prints each Rust error with the crate and source location. Cargo build-script errors keep their own output. A nonzero exit means a check, build or test failed, or an unfinished crate did not compile. Use the summary to distinguish these cases.

Docker can download images, packages and locked Cargo dependencies. The source copy, checks and tests have no external network. The script removes the snapshot volume on exit and keeps the separate `felan-windows-check-cargo` cache. The test container starts with a fresh Wine prefix, home and agent directory. No TypeScript build or recording is needed to reproduce the compiler results. See [WORKLIST.md](WORKLIST.md) for what the check found and which parts of the original the port still needs.
