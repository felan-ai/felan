#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || ( $1 != arm64 && $1 != amd64 ) ]]; then
  echo 'Usage: linux-smoke-image.sh <arm64|amd64>' >&2; exit 2
fi
here=$(cd "$(dirname "$0")" && pwd -P)
image="felan-packaging-smoke:$1"
if ! docker image inspect "$image" >/dev/null 2>&1; then
  docker build --platform "linux/$1" -f "$here/Dockerfile.smoke" -t "$image" "$here" >&2
fi
[[ $(docker image inspect "$image" --format '{{.Architecture}}') == "$1" ]]
printf '%s\n' "$image"
