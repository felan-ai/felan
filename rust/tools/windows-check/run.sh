#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo "Usage: $0 [--wine]" >&2
    exit 2
}

wine=0
case ${1:-} in
    '') ;;
    --wine) wine=1 ;;
    *) usage ;;
esac
(($# <= 1)) || usage

image=felan-windows-check:rust1.100.0
wine_image=felan-windows-check:wine64
cache=felan-windows-check-cargo
cache_path=/tmp/felan-rust-target/w0
target=x86_64-pc-windows-gnu
tool=$(cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$tool/../../.."

export WINDOWS_CHECK_WIP=${FELAN_WINDOWS_CHECK_WIP:-felan-tui felan-models-mistral felan-cli}
docker build --platform linux/arm64 --tag "$image" - <"$tool/Dockerfile"
docker volume create "$cache" >/dev/null
copy=$(docker volume create)
container="felan-windows-check-${copy:0:12}"
trap 'docker rm -f "$container" >/dev/null 2>&1 || true; docker volume rm "$copy" >/dev/null' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf '\nWorktree commit: '
git rev-parse HEAD
printf 'Worktree status before copy:\n'
git status --short --untracked-files=normal

git ls-files --deduplicate -z --cached --others --exclude-standard -- \
    rust apps/daemon/package.json apps/felan/package.json apps/felan/src/host.json \
    ':(glob)packages/ext-*/package.json' ':(glob)packages/ext-*/LICENSE' ':(glob)packages/ext-*/NOTICE' \
    packages/ext-claude-code/test/upstream/fixtures/pi-history-310.jsonl \
    packages/ext-claude-code/src/managed/agent-sdk-package-lock.json |
    docker run --rm --init --name "$container" --platform linux/arm64 --network none -i \
        --mount "type=bind,source=$PWD,target=/source,readonly" \
        --mount "type=volume,source=$copy,target=/work" \
        "$image" bash -euo pipefail -c '
            while IFS= read -r -d "" path; do
                case "/$path/" in
                    */node_modules/* | */dist/* | */target/* | */.git/* | */.env/* | */.env.*/* | */.npmrc/*) continue ;;
                esac
                if [[ -f /source/$path || -L /source/$path ]]; then
                    printf "%s\0" "$path"
                fi
            done | tar -C /source --null --no-recursion -T - -cf - | tar -xf -
            printf "Snapshot regular files SHA256: "
            find . -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum
            sha256sum rust/Cargo.lock
        '

run_container() {
    local network=$1
    shift
    docker run --rm --init --name "$container" --platform linux/arm64 --network "$network" \
        --mount "type=volume,source=$copy,target=/work" \
        --mount "type=volume,source=$cache,target=$cache_path" \
        --env WINDOWS_CHECK_WIP --workdir /work/rust "$image" "$@"
}

fetch=(cargo fetch --locked --target "$target")
if [[ -n $WINDOWS_CHECK_WIP ]]; then fetch+=(--target aarch64-unknown-linux-gnu); fi
run_container bridge "${fetch[@]}"

status=0
run_container none python3 tools/windows-check/check.py "$wine" || status=$?
if ((wine)); then
    if docker build --platform linux/amd64 --tag "$wine_image" - <"$tool/Wine.Dockerfile"; then
        docker run --rm --init --name "$container" --platform linux/amd64 --network none \
            --mount "type=volume,source=$copy,target=/work,readonly" \
            --mount "type=volume,source=$cache,target=$cache_path,readonly" \
            "$wine_image" bash /work/rust/tools/windows-check/wine.sh || status=1
    else
        status=1
    fi
fi
exit "$status"
