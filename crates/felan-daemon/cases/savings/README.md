# Mixed savings generations

Run these commands from the worktree root with Node 22.23.4 and the existing TypeScript build.

```sh
node crates/felan-daemon/cases/savings/record.mjs compare
scripts/test-isolated.sh env CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" CARGO_TARGET_DIR=/tmp/felan-rust-target/k25 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p felan-daemon --lib provider::usage::tests
```

To record again, keep a copy of `reference.json` outside this directory and run `node crates/felan-daemon/cases/savings/record.mjs record`. The recorder only writes a new file if two captures agree. It runs the original `/savings` command handler, the bounded usage query, and compaction with and without cancellation against temporary storage. It removes the random UUID from the compaction filename, but keeps the day bounds and file contents. The Rust tests replay the same input and compare the rendered dashboard, the paths read by the bounded query, the order of archive writes and snapshot removals, and the archive and live files left by compaction.
