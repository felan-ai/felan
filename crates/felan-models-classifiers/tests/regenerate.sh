#!/bin/sh
set -eu
if ! node=$(command -v node); then
  echo 'Skipping regeneration: Node.js is not installed. Rust replay uses matrix.jsonl.' >&2
  exit 0
fi
exec env -i PATH="$(dirname "$node"):/usr/bin:/bin" "$node" "$(dirname "$0")/record.mjs" "$@"
