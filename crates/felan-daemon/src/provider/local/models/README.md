# Local model and sign-in checks

The typed host tests use request and response recordings from the installed Pi adapter. To record those again, use the recorder in `crates/felan-models-classifiers`. The daemon tests send the same requests through loopback with fixture credentials. They do not use a provider account.

Use Node.js 22.23.4 and the existing TypeScript build. From the worktree root, generate the export assets and check the OAuth page recordings with:

```sh
scripts/test-isolated.sh node crates/felan-daemon/tests/export-template.mjs
scripts/test-isolated.sh node crates/felan-daemon/tests/record-oauth-pages.mjs
```

The export recorder checks all three themes against the installed Pi exporter, including the literal Highlight.js replacement and the currency marker. The OAuth recorder checks the four callback pages and closes an idle socket before a second sign-in binds the same port.

Run the daemon tests through the isolated test runner:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k27 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
scripts/test-isolated.sh env "CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}" \
  "CARGO_TARGET_DIR=$CARGO_TARGET_DIR" CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
  cargo test -p felan-daemon --offline --features migration -- --test-threads=2
```

For session captures, use the commands in `migration/session-cases/k12/README.md` and `migration/session-cases/k19/README.md`. For HTML export, compare `session-export-html` with `FELAN_COMPARE_HOST=m1` and again with `FELAN_COMPARE_HOST=k4`. Run one comparison at a time.
