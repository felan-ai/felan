#!/bin/sh
set -eu
if ! command -v node >/dev/null 2>&1; then
  echo 'Skipping regeneration: node is missing. The Rust test still replays the saved cases.'
  exit 0
fi
exec node "$(dirname "$0")/generate.mjs"
