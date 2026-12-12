#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ( $2 != native && $2 != rustls ) ]]; then
  echo 'Usage: tls.sh <absolute path to tls-probe> <native|rustls>' >&2
  exit 2
fi
here=$(cd "$(dirname "$0")" && pwd -P)
fixture=$(mktemp -d /tmp/felan-tls.XXXXXXXX)
trap 'rm -rf -- "$fixture"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
node "$here/tls/check.mjs" "$fixture" "$1" "$2"
