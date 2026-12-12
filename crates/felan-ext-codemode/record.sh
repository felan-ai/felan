#!/bin/sh
set -eu

node=$(command -v node)
root=$(mktemp -d /tmp/felan-codemode.XXXXXX)
trap 'rm -rf "$root"' EXIT
trap 'exit 1' INT TERM
mkdir "$root/home" "$root/agent" "$root/bin"
for name in claude agy; do
  printf '#!/bin/sh\nexit 127\n' > "$root/bin/$name"
  chmod +x "$root/bin/$name"
done

env -i TMPDIR="$root" HOME="$root/home" FELAN_AGENT_DIR="$root/agent" \
  FELAN_DEPENDENCY_INSTALLS=deny PATH="$root/bin:$PATH" \
  /usr/bin/sandbox-exec -p '(version 1) (allow default) (deny network*) (deny process-fork)' \
  "$node" "$(dirname "$0")/record.mjs" "$@"
