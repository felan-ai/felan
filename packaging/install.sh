#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 3 ]]; then echo 'Usage: install.sh <target> <main.tgz> <platform.tgz>' >&2; exit 2; fi
here=$(cd "$(dirname "$0")" && pwd -P)
main=$(cd "$(dirname "$2")" && pwd -P)/$(basename "$2")
platform=$(cd "$(dirname "$3")" && pwd -P)/$(basename "$3")
case "$1:$(uname -sm)" in
  'aarch64-apple-darwin:Darwin arm64'|'x86_64-apple-darwin:Darwin x86_64')
    node "$here/smoke.mjs" install "$here/reference.json" "$main" "$platform" ;;
  'x86_64-apple-darwin:Darwin arm64')
    node=${FELAN_X64_NODE:?Set FELAN_X64_NODE to the absolute path to the Intel Node executable.}
    [[ $node == /* && -x $node ]] || { echo 'FELAN_X64_NODE must be an absolute executable path.' >&2; exit 2; }
    PATH="$(dirname "$node"):$PATH" arch -x86_64 "$node" "$here/smoke.mjs" install "$here/reference.json" "$main" "$platform" ;;
  aarch64-unknown-linux-gnu:*|x86_64-unknown-linux-gnu:*)
    arch=arm64
    if [[ $1 == x86_64-* ]]; then arch=amd64; fi
    image=$("$here/linux-smoke-image.sh" "$arch")
    docker run --rm --platform "linux/$arch" --network none \
      -v "$here:/packaging:ro" -v "$main:/main.tgz:ro" -v "$platform:/platform.tgz:ro" "$image" \
      node /packaging/smoke.mjs install /packaging/reference.json /main.tgz /platform.tgz ;;
  *) echo "Cannot install target $1 on $(uname -sm)." >&2; exit 2 ;;
esac
