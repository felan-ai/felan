#!/bin/sh
set -eu

node=$(command -v node)
original=$(cd original && pwd -P)
fixture=$(mktemp -d /tmp/felan-markdown-record.XXXXXX)
trap 'rm -rf "$fixture"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$fixture/bin" "$fixture/home" "$fixture/agent" "$fixture/tmp"
for cli in claude agy; do
    printf '#!/bin/sh\nexit 127\n' > "$fixture/bin/$cli"
    chmod 700 "$fixture/bin/$cli"
done

if [ "$#" -gt 1 ]; then
    printf '%s\n' 'Usage: sh crates/felan-tui-markdown/cases/record.sh [previous-markdown.jsonl]' >&2
    exit 2
fi
corpus_read="--allow-fs-read=${1:-.}"

/usr/bin/perl -e 'alarm shift; exec @ARGV' 60 /usr/bin/env -i \
    HOME="$fixture/home" TMPDIR="$fixture/tmp" FELAN_AGENT_DIR="$fixture/agent" \
    FELAN_DEPENDENCY_INSTALLS=deny PATH="$fixture/bin" \
    /usr/bin/sandbox-exec -D "node=$node" -p \
    '(version 1) (allow default) (deny network*) (deny process-exec) (allow process-exec (literal (param "node")))' \
    "$node" --permission --allow-fs-read=. "--allow-fs-read=$original" "$corpus_read" --allow-fs-write=crates/felan-tui-markdown/cases \
    crates/felan-tui-markdown/cases/record.mjs "$@"
