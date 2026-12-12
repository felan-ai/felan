#!/bin/sh
set -eu
if ! node=$(command -v node); then
  echo 'Skipping regeneration: node is missing. The Rust test still replays the saved cases.'
  exit 0
fi
root=$(mktemp -d /tmp/felan-anthropic-matrix.XXXXXX)
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$root/home" "$root/pi" "$root/felan" "$root/tmp" "$root/bin"
for cli in claude agy; do
  printf '#!/bin/sh\nexit 127\n' > "$root/bin/$cli"
  chmod 700 "$root/bin/$cli"
done
env -i HOME="$root/home" PI_CODING_AGENT_DIR="$root/pi" \
  FELAN_AGENT_DIR="$root/felan" TMPDIR="$root/tmp" PATH="$root/bin:/usr/bin:/bin" \
  PI_OFFLINE=1 FELAN_DEPENDENCY_INSTALLS=deny "$node" "$(dirname "$0")/generate.mjs"
