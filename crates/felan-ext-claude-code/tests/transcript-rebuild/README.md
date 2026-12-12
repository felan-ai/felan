# Transcript rebuild recordings

Run this from the repository root with Node 22.23.4 on `PATH` and the TypeScript workspace already built:

```sh
sh crates/felan-ext-claude-code/tests/transcript-rebuild/record.sh
```

The command compares fresh output with the saved recordings. Add `--write` to replace the recordings. The runner gives Node 30 seconds in a dedicated `./fixture` under `/tmp`. It clears the inherited environment, denies child processes and network access, and removes the scratch directory on exit. It never starts Claude Code or the Felan daemon.

The recorder calls `__test.syncSharedSession` from the built bridge to get the rebuild cases. For converted inputs that Pi cannot produce, it calls the same attachment, pairing and session I/O functions directly. The integrity cases call the built `session-verify.js`. The recorder fixes the clock at the end of a leap day. It checks generated ID formats, parent links, record timestamps and the shared slug before replacing the generated IDs and slug with placeholders. It also replaces the scratch path and the disk size of the unreadable directory. All other record bytes and warning text stay in the comparison.

`normalization.txt` records canonical decompositions, compositions and combining-class order from Node's `String.prototype.normalize`. The Rust rebuild uses those tables to match Node 22 without a runtime dependency on Node or a new Cargo dependency. The recorder also captures NFC results for paths and combining sequences. `replay.rs` compares these recordings with the Rust build and does not start Node. Set the Cargo environment from `crates/AGENTS.md`, then run `cargo test --locked -p felan-ext-claude-code rebuild::tests`.
