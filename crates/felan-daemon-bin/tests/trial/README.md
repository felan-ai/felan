# Trial target checks

`record.mjs` calls the built TypeScript credential storage with an in-memory keyring entry factory. It records service names and invalid namespace handling without using Keychain or opening a socket. Run it from the Rust checkout with Node 22.23.4 and the existing TypeScript build:

```sh
repo="$PWD"
node_bin="$(command -v node)"
scratch="$(mktemp -d /tmp/t1-record.XXXXXXXX)"
(
  trap 'rmdir "$scratch/home" "$scratch/agent" "$scratch/work" "$scratch"' EXIT
  mkdir "$scratch/home" "$scratch/agent" "$scratch/work"
  cd "$scratch/work"
  env -i HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch" \
    "$node_bin" "$repo/crates/felan-daemon-bin/tests/trial/record.mjs"
)
```

Replay the recording and run the trial process tests from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/t1
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo test -p felan-cli -p felan-client -p felan-daemon -p felan-daemon-bin
cargo test -p felan-cli -p felan-client -p felan-daemon -p felan-daemon-bin --features migration
```

The trial process tests use a new directory under `/tmp` for each case. The scripted model listens on loopback and uses the same `fixture/script` OpenAI completions configuration as the daemon's model tests. The tests do not use a provider account or Keychain.
