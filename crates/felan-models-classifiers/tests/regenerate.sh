#!/bin/sh
set -eu
node=$(command -v node)
scratch=$(mktemp -d /tmp/felan-classifiers-record.XXXXXX)
trap 'rmdir "$scratch"' EXIT
env -i HOME="$scratch" TMPDIR="$scratch" FELAN_AGENT_DIR="$scratch" \
  PATH="$(dirname "$node"):/usr/bin:/bin" "$node" "$(dirname "$0")/record.mjs" "$@"
