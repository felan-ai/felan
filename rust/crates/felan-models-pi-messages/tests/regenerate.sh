#!/bin/sh
set -eu
if ! command -v node >/dev/null 2>&1; then
  echo 'Skipping regeneration: Node is not installed. Rust replay uses matrix.jsonl.' >&2
  exit 0
fi
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
node=$(command -v node)
scratch=$(mktemp -d /tmp/felan-p8-record.XXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
env -i HOME="$scratch" TMPDIR="$scratch" FELAN_AGENT_DIR="$scratch" "$node" "$here/record.mjs" "$@"
