# Projection recordings

Run `node crates/felan-daemon/tests/projection/record.mjs /tmp/projection.json` with Node 22 and the built TypeScript daemon. The `navigation` sequence reads the same cursor before and after the branch grows, then checks the response when the anchor leaves the branch. The snapshot bounds cases record the cursor after history entries are dropped.

Run `cargo test -p felan-daemon --features migration --test projection` to record and replay the original in the test. The test compares the cursor bytes without normalizing or decoding them.
