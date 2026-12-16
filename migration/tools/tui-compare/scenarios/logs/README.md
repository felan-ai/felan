# Launch history and client logs

Run from the Rust worktree on macOS with Node.js 22.23.4, the built TypeScript workspace and tmux. Without a comparison slot, wait for any other migration comparison to finish first. Set `FELAN_COMPARE_SLOT` to an exclusively owned slot from 1 to 9 to use that slot's tmux fixture roots beside other runs. Without it, the runner keeps its fresh random roots under `/tmp`. It denies access to the account home and allows only the fixture's Unix sockets. No model request is expected.

Record the original files:

```sh
node migration/tools/tui-compare/scenarios/logs/run.mjs --pair ts,ts --record
node migration/tools/tui-compare/scenarios/logs/record-terminal.mjs
```

Compare the launch history, diagnostic records after a clean exit, and behavior when the diagnostic directory cannot be created:

```sh
node migration/tools/tui-compare/scenarios/logs/run.mjs --pair ts,ts
export FELAN_TUI_RUST_CLIENT=/tmp/felan-rust-target/v12c/release/felan
node migration/tools/tui-compare/scenarios/logs/run.mjs --clients ts,rust --pair ts,ts
node migration/tools/tui-compare/scenarios/logs/run.mjs --clients ts,rust --pair ts,rust
```

Use `--scenario v12c-launch-history`, `--scenario client-log` or `--scenario client-log-unwritable` to select one case. The launch history case cancels the startup login, then checks that the launch message is still the draft and can be recalled with Up after clearing it. The client must exit without attaching or sending a model request. This case uses its own runner because the catalog runner waits for a session attachment before it sends keys.

The diagnostic comparison replaces timestamps, process and session IDs, daemon instance IDs and the elapsed attach time. It checks the rest of the records, their order, and the file and directory modes. `write_log_matches_original` in `felan-tui-screen` compares the exact bytes that pi-tui writes for a short script. Run it with `cargo test -p felan-tui-screen write_log_matches_original`.
