# llama.cpp session recordings

This host uses the M1 host configuration. Its scenarios turn on `piExtensions.llamaCpp` in the fixture's settings. The router binds `127.0.0.1:39180` because its address appears in dialogs. The fixture checks synthetic credentials without capturing the authorization header. It serves only scripted requests and keeps `PI_OFFLINE` set. The `/llama` command asks for network discovery explicitly, so it can still query this router.

The original Felan host does not register llama.cpp in its host setup catalog or login worker. `llama-no-router` records that its setup request is rejected before the first prompt. The llama.cpp library recordings cover the router validation and credential payload used by the Pi login flow. The session scenarios seed that credential instead. `llama-discovered-models` discovers loaded, sleeping and autoloadable unloaded presets with `/llama` and opens a new session to check that the daemon restored them. `llama-refresh-failure` exercises a failed refresh through the same command, since host setup cannot initiate it. `llama-chat` uses a seeded model, and the two unload cases cover a successful operation and a router refusal.

Felan constructs the Hugging Face client with its public default address, with no endpoint setting. These session cases do not open it. The llama.cpp crate recordings and the daemon test `download_chooses_a_gated_repository_and_quantization` exercise the lookups with fixture responses.

Use Node.js 22.23.4 and the existing TypeScript build. From the worktree root, check `ps` before each runner invocation and wait for any active comparison to finish. The recorder runs each case twice before writing a reference and does not overwrite existing recordings without `--refresh`.

```sh
export FELAN_COMPARE_HOST=k16
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
node migration/tools/session-compare/run.mjs record --daemon ts
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon ts
```

Build the release daemon in a separate target directory before comparing it.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k16 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
(/opt/homebrew/bin/cargo build --release --offline -p felan-daemon-bin)
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```
