#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then echo 'Usage: audit.sh <assets|update> <commit>' >&2; exit 2; fi
here=$(cd "$(dirname "$0")" && pwd -P)
repo=$(git -C "$here" rev-parse --show-toplevel)
commit=$(git -C "$repo" rev-parse --verify "$2^{commit}")
case "$1" in
  assets)
    git -C "$repo" grep -nE 'import\.meta\.(resolve|url)|createRequire\(|require\.resolve\(' "$commit" -- \
      apps/felan/src apps/daemon/src packages ':(exclude)**/*.test.*' ':(exclude)**/test/**' ':(exclude)**/tests/**'
    git -C "$repo" grep -nE 'include_(str|bytes)!|env!\("CARGO_MANIFEST_DIR"\)|current_exe\(' "$commit" -- \
      'rust/crates/**/src/**' ':(exclude)**/*test*.rs' ':(exclude)**/tests/**' ;;
  update)
    for file in apps/felan/src/{update,update-daemon}.ts rust/crates/felan-cli/src/update.rs; do
      printf '\n%s\n' "$file"
      git -C "$repo" show "$commit:$file" | nl -ba
    done ;;
  *) echo 'Usage: audit.sh <assets|update> <commit>' >&2; exit 2 ;;
esac
