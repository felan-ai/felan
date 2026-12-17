#!/bin/sh
set -eu
umask 022

case ${1-} in
  --write|'') ;;
  *) printf 'Usage: %s [--write]\n' "$0" >&2; exit 2 ;;
esac

root=$(cd "$(dirname "$0")/../../../.." && pwd -P)
original=$(cd "$root/original" && pwd -P)
tests="$root/crates/felan-ext-claude-code/tests/transcript-rebuild"
node=$(command -v node)
scratch=$(mktemp -d /tmp/cc-rebuild-record.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
trap 'exit 1' HUP INT TERM
cd "$scratch"
scratch=$(pwd -P)
fixture="$scratch/fixture"
mkdir -p "$fixture/bin" "$fixture/home" "$fixture/tmp" "$fixture/agent"
mkdir -p "$fixture/preserve-canonical-symlink-path/actual"
ln -s actual "$fixture/preserve-canonical-symlink-path/alias"
for tool in claude agy pnpm npm npx bun docker; do
  printf '#!/bin/sh\nexit 99\n' > "$fixture/bin/$tool"
  chmod +x "$fixture/bin/$tool"
done

set -- "${1-}" "$node" --permission "--allow-fs-read=$root" \
  "--allow-fs-read=$original" \
  "--allow-fs-read=$fixture" "--allow-fs-write=$fixture" "$tests/record.mjs"
mode=$1
shift
if [ -x /usr/bin/sandbox-exec ]; then
  set -- /usr/bin/sandbox-exec -p '(version 1) (allow default) (deny network*)' "$@"
fi
env -i HOME="$fixture/home" TMPDIR="$fixture/tmp" FELAN_AGENT_DIR="$fixture/agent" \
  PI_CODING_AGENT_DIR="$fixture/agent" FELAN_DEPENDENCY_INSTALLS=deny PATH="$fixture/bin" \
  /usr/bin/perl -e 'alarm shift; exec @ARGV or die $!' 30 "$@"

for file in recorded.jsonl normalization.txt; do
  if [ "$mode" = --write ]; then
    cp "$fixture/$file" "$tests/$file"
  else
    cmp "$fixture/$file" "$tests/$file"
  fi
done
