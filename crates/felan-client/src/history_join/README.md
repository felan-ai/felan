# History join cases

Run `node crates/felan-client/src/history_join/record.mjs` with Node 22 and the built TypeScript client to record the cases. Run it twice and compare the files before replacing the reference. Pass an output path to keep the current reference during a check.

Run `cargo test -p felan-client recorded_history_joins` to replay the reference without Node. The cases cover a live append, a branch change that drops the join point, and the same transcript entries receiving new message IDs after a restart.
