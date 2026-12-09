# Record and compare editor and navigation scenarios

Run these commands from the worktree root on macOS with Node 22.23.4, the built TypeScript workspace and `/opt/homebrew/bin/tmux`. Use one comparison process at a time. Wait for any other `tui-compare`, `session-compare`, `cli-compare`, `acp-compare`, `verify` or `linux-check` run to finish before starting one here.

Pass `--scenario` for each case you want to check. All cases in `v13.mjs` use the original host. To reproduce a case in `pending`, temporarily move it to `original` in your local copy of `v13.mjs`. Put it back in `pending` after the check if either Rust run still differs.

The runner records the TypeScript pane afresh in every invocation. It writes plain text and ANSI captures to the artifact directory printed on startup. `--keep` also records the scripted provider requests, which let you check the full text of the expanded paste and the ask-user answer.

```sh
for round in 1 2; do
  node migration/tools/tui-compare/run.mjs --pair ts,ts --scenario v13-at-files --keep || break
done
```

Use a release build of `felan-cli`. If other changes are in progress in the worktree, build from a clean archive of the revision you want to test and run the comparison from the worktree. The following commands assume the binary is at `/tmp/felan-rust-target/v13/release/felan`.

```sh
export FELAN_TUI_RUST_CLIENT=/tmp/felan-rust-target/v13/release/felan
export FELAN_TUI_RUST_DAEMON=self
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,ts --scenario v13-at-files --keep
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,rust --scenario v13-at-files --keep
```

The TypeScript client looks up `fd` on its isolated `PATH`. `fd.mjs` implements the part of its search command these fixtures use. It reads the fixture tree rather than returning a canned list. Both clients use the same files, and the Rust client uses its own filesystem walker. The fixture shell creates the space in the filename and writes a file inside the isolated home because the runner's file map cannot express either one. Paste and mouse steps send terminal sequences without reading or writing a clipboard.
