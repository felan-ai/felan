# Codemode session scenarios

The three scenarios use `host.k15.json`, a loopback model, an isolated daemon and a fixture file. The scripts record the `read` and `bash` declarations and call `read`, `bash` and `ls`. Felan's TypeScript runtime wrapper keeps Pi's object schema for `bash` but returns text, so reading its `.output` field yields `undefined`. The `only` case checks that the model sees just `codemode` and the script can still call the built-in tools.

Each case waits for the user message before releasing the first model response and for the tool result's branch update before releasing the final response. A short command keeps the fixture tool running through the first batch of tool frames on both daemons.

From the repository root, use Node 22.23.4 and the existing TypeScript build:

```sh
node migration/session-cases/k15/record.mjs record --daemon ts
node migration/session-cases/k15/record.mjs compare --daemon ts
```

The recorder writes missing references only if two TypeScript runs agree. To check the Rust daemon, build it in a separate target directory:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k15b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --release -p felan-daemon-bin
node migration/session-cases/k15/record.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

Replace `compare` with `probe` to compare fresh runs of both daemons without a reference. Run only one session comparison at a time.
