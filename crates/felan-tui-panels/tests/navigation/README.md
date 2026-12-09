# Panel navigation recordings

Run the recorder from the repository root with Node.js 22.23.4 and the existing TypeScript build. It calls the original components with a terminal stub and reuses fixture inputs from `cases/panels.jsonl`. It does not start a client or a daemon.

```sh
(
  scratch=$(mktemp -d /tmp/felan-panel-navigation.XXXXXX) || exit 1
  trap 'rm -rf "$scratch"' EXIT
  mkdir "$scratch/home" "$scratch/agent" "$scratch/tmp" || exit 1
  HOME="$scratch/home" FELAN_AGENT_DIR="$scratch/agent" TMPDIR="$scratch/tmp" \
    TZ=UTC LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 \
    node crates/felan-tui-panels/tests/navigation/record.mjs
)
```

The recorder writes `frames.jsonl` beside the script. `cargo test -p felan-tui-panels --test parity -- --nocapture` checks the restored screens and the actions sent after each remount.
