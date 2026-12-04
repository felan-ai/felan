#!/bin/sh
set -eu
dir=${0%/*}
export NODE_OPTIONS="--import=$dir/stand-in.mjs"
exec "$dir/../node" "$dir/../apps/felan/dist/cli.js" "$@"
