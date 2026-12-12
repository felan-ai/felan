# Codemode session scenarios

The three scenarios use `host.k15.json`, a loopback model, an isolated daemon and a fixture file. The scripts record the `read` and `bash` declarations and call `read`, `bash` and `ls`. Felan's TypeScript runtime wrapper keeps Pi's object schema for `bash` but returns text, so reading its `.output` field yields `undefined`. The `only` case checks that the model sees just `codemode` and the script can still call the built-in tools.

Pi 1.10.0 puts the installed path of `docs/codemode.md` in the codemode tool description. The Rust daemon has no installed Pi package and uses the pinned Pi 1.10.0 document URL instead. This recorder replaces those exact pointers with `<codemode-docs>` only in the codemode description in provider requests, daemon catalogs and stored tool declarations. It still compares the rest of each artifact under the existing comparison rules.

Two fixture sessions occupy the daemon's two default codemode workers. After the main assistant entry's branch update, the driver releases one worker so the main script can start. An approval on the parent would hold the initial tool frame, but it would still leave a gap between the parent's first progress update and the first call from WebAssembly.

Each main script ends with a Bash call to `k15-hold`. The driver releases the command only after it sees the running Bash frame and the first fixture session's tool result. The read and directory listing cases also wait for their own nested calls to finish before Bash is released. The driver releases the final model response after the main tool result's branch update. The shell stub waits for a release file. No daemon waits to match another daemon's timing.

From the repository root, use macOS, Node 22.23.4 and the existing TypeScript build:

```sh
node migration/session-cases/k15/record.mjs record --daemon ts
node migration/session-cases/k15/record.mjs compare --daemon ts
```

The recorder writes missing references only if two TypeScript runs agree. Move the old case directories out of `migration/session-cases/reference-k15/` before replacing them. A comparison reports the first difference for each mismatching scenario and exits with status 1 if any scenario fails. To check the Rust daemon, build it in a separate target directory:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/x21 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo build --locked --release -p felan-daemon-bin
node migration/session-cases/k15/record.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

Replace `compare` with `probe` to compare fresh runs of both daemons without a reference. Check for active comparison tools and recorders with `ps` before starting. Run only one comparison at a time and put a time limit around it. The daemon launcher restricts outbound Internet connections to loopback. The comparison fixture denies installers, puts fake `claude` and `agy` on `PATH`, and uses an isolated runtime directory, home directory and agent directory.

Run the documentation pointer tests with `node --test migration/session-cases/k15/recording.test.mjs`.

## Configured Bash wait

`bash-foreground-cap` uses the M1 host. It configures a 0.25 second cap and requests 180000 seconds. The command creates a file that a second launch cannot overwrite. The driver releases the command only after the tool returns a running job. The fixture provides `setsid` because macOS does not let the sandbox launch its setuid `ps` to verify a new process group. The recorder checks that the result did not arrive before the cap and that the same job finishes once. It compares the Bash declaration and stable promotion and completion fields without recording job IDs, paths, process IDs or timestamps.

Use the isolated session recorder one case at a time:

```sh
node migration/session-cases/k15/record-bash-foreground-cap.mjs record --daemon ts
node migration/session-cases/k15/record-bash-foreground-cap.mjs compare --daemon ts
node migration/session-cases/k15/record-bash-foreground-cap.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

The recorder writes the reference only after two TypeScript runs agree. Move the old `reference-k15/bash-foreground-cap/contract.json` aside before recording again.
