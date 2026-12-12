#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
case ${1:-local} in
  local)
    for script in "$here"/*.sh; do bash -n "$script"; done
    for script in "$here"/*.mjs "$here"/*.cjs "$here"/tls/*.mjs; do node --check "$script"; done
    rustfmt --check --edition 2024 "$here/../crates/felan-tls/examples/tls-probe.rs"
    node --test "$here/launcher.test.mjs" ;;
  workflow)
    if ! command -v actionlint >/dev/null; then
      echo 'Install actionlint to check the workflow template.' >&2
      exit 1
    fi
    actionlint "$here/release.yml" ;;
  *) echo 'Usage: check.sh [local|workflow]' >&2; exit 2 ;;
esac
