# Runtime parity checks

Run the runtime tests from the repository root with Node 22.23.4 on `PATH` and the TypeScript workspace already built:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/runtime-check
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
/opt/homebrew/bin/cargo test -p felan-runtime
```

Use `cargo` in place of `/opt/homebrew/bin/cargo` on Linux. `tests/parity.rs` runs `tests/reference.mjs` in a temporary directory to get the expected results from the TypeScript `HostAgentRuntime`. There is no saved PTY recording to update. To check the PTY cases alone, append `--test parity real_pty_io_unicode_ctrl_c_and_cwd_containment` to the command. Run this check on both macOS and Linux because their node-pty helpers report startup failures differently.
