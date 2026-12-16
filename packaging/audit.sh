#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then echo 'Usage: audit.sh <assets|update> <commit>' >&2; exit 2; fi
here=$(cd "$(dirname "$0")" && pwd -P)
repo=$(git -C "$here" rev-parse --show-toplevel)
commit=$(git -C "$repo" rev-parse --verify "$2^{commit}")
node "$repo/migration/tools/original/setup.mjs" check
original_commit=$(cat "$repo/migration/ORIGINAL")
case "$1" in
  assets)
    git -C "$repo/original" grep -nE 'import\.meta\.(resolve|url)|createRequire\(|require\.resolve\(' "$original_commit" -- \
      apps/felan/src apps/daemon/src packages ':(exclude)**/*.test.*' ':(exclude)**/test/**' ':(exclude)**/tests/**'
    git -C "$repo" grep -nE 'include_(str|bytes)!|env!\("CARGO_MANIFEST_DIR"\)|current_exe\(' "$commit" -- \
      'crates/**/src/**' ':(exclude)**/*test*.rs' ':(exclude)**/tests/**' ;;
  update)
    for file in apps/felan/src/{update,update-daemon}.ts crates/felan-cli/src/update.rs; do
      printf '\n%s\n' "$file"
      if [[ $file == apps/* ]]; then
        git -C "$repo/original" show "$original_commit:$file" | nl -ba
      else
        git -C "$repo" show "$commit:$file" | nl -ba
      fi
    done ;;
  *) echo 'Usage: audit.sh <assets|update> <commit>' >&2; exit 2 ;;
esac
