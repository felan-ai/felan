#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || ( $1 != arm64 && $1 != amd64 ) ]]; then
    echo 'Usage: tls.sh <arm64|amd64>' >&2
    exit 2
fi
platform=$1
case "$platform" in
    arm64) target=aarch64-unknown-linux-gnu ;;
    amd64) target=x86_64-unknown-linux-gnu ;;
esac
repo=$(cd -- "$(dirname -- "$0")/../../.." && pwd -P)
image=${FELAN_LINUX_BUILDER:-felan-linux-check:rust1.100.0-node22.23.4}
smoke=${FELAN_LINUX_TLS_SMOKE_IMAGE:-debian:bookworm-slim}
registry=${FELAN_LINUX_TLS_REGISTRY:-${CARGO_HOME:-$HOME/.cargo}/registry}
[[ -d $registry ]] || { echo "Cargo registry cache not found: $registry" >&2; exit 2; }
registry=$(cd -- "$registry" && pwd -P)
work=$(mktemp -d /tmp/felan-linux-tls.XXXXXXXX)
container="felan-linux-tls-${work##*.}"
trap 'docker rm -f "$container" >/dev/null 2>&1 || true; rm -rf -- "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir "$work/src" "$work/out"
# The whole tree: tests of the daemon read host configurations and recordings under migration/.
git -C "$repo" ls-files --deduplicate -z --cached --others --exclude-standard |
    while IFS= read -r -d '' path; do
        case "/$path/" in */.env/*|*/.env.*/*|*/.npmrc/*) continue ;; esac
        if [[ -f $repo/$path || -L $repo/$path ]]; then printf '%s\0' "$path"; fi
    done | tar -C "$repo" --null -T - -cf - | tar -C "$work/src" -xf -

uid=$(id -u):$(id -g)
# The image's own user: one test resolves the home directory of the real account, which a
# user id without an entry in the image does not have.
docker run --pull never --rm --init --name "$container" --platform linux/arm64 --network none \
    --mount "type=bind,source=$work,target=/check" \
    --mount "type=bind,source=$registry,target=/registry,readonly" -w /check/src \
    -e CARGO_HOME=/check/cargo-home -e CARGO_TARGET_DIR=/check/target -e CARGO_NET_OFFLINE=true \
    "$image" bash -euo pipefail -c '
        fixture=$(mktemp -d /tmp/felan-linux-tls.XXXXXXXX)
        trap '\''rm -rf -- "$fixture"'\'' EXIT
        export HOME="$fixture/home" TMPDIR="$fixture/tmp" FELAN_AGENT_DIR="$fixture/agent"
        export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 RUST_TEST_THREADS=2
        mkdir -p "$HOME" "$TMPDIR" "$FELAN_AGENT_DIR" "$CARGO_HOME/registry"
        cp -R /registry/. "$CARGO_HOME/registry/"
        target=$1
        timeout -k 10s 35m cargo build --locked --release --jobs 2 --target "$target" -p felan-cli -p felan-daemon-bin
        cp "$CARGO_TARGET_DIR/$target/release/"{felan,felan-daemon} /check/out/
        cargo tree --locked -p felan-cli --target "$target" -e normal,build --prefix none --format "{p}|{l}" |
            node packaging/licenses.mjs /check/licenses "$target"
        timeout -k 10s 10m cargo build --locked --jobs 2 -p felan-tls --features websocket --example tls-probe
        timeout -k 10s 2m packaging/tls.sh "$CARGO_TARGET_DIR/debug/examples/tls-probe" rustls
        cargo metadata --no-deps --format-version 1 --locked >"$fixture/metadata.json"
        mapfile -t crates < <(node -e '\''const {packages} = require(process.argv[1]);
          for (const p of packages) {
            if (p.dependencies.some(d => ["reqwest", "tokio-tungstenite"].includes(d.name))) console.log(p.name);
          }'\'' "$fixture/metadata.json")
        ((${#crates[@]} > 0))
        args=()
        for crate in "${crates[@]}"; do args+=(-p "$crate"); done
        timeout -k 10s 35m cargo test --locked --jobs 2 --no-fail-fast "${args[@]}" --features felan-tls/websocket
        printf "Client-crate tests passed for %s packages.\n" "${#crates[@]}"
    ' bash "$target"

docker run --pull never --rm --init --name "$container" --platform "linux/$platform" --network none \
    --user "$uid" --mount "type=bind,source=$work/out,target=/out,readonly" "$smoke" bash -euo pipefail -c '
        if [[ $(dpkg-query -W -f='\''${db:Status-Status}'\'' libssl3 2>/dev/null || true) == installed ]]; then
            echo "The smoke image must not have libssl3 installed." >&2
            exit 1
        fi
        # A daemon must start where no certificate is installed, as the original does.
        if [[ -e /etc/ssl/certs/ca-certificates.crt || -n ${SSL_CERT_FILE-}${SSL_CERT_DIR-} ]]; then
            echo "The smoke image must not have a certificate bundle." >&2
            exit 1
        fi
        for binary in /out/felan /out/felan-daemon; do
            links=$(ldd "$binary")
            printf "%s:\n%s\n" "$binary" "$links"
            if grep -Eq "libssl|libcrypto|not found" <<<"$links"; then exit 1; fi
        done
        root=$(mktemp -d /tmp/felan-linux-tls.XXXXXXXX)
        daemon=
        trap '\''if [[ -n $daemon ]]; then kill "$daemon" 2>/dev/null || true; wait "$daemon" || true; fi; rm -rf -- "$root"'\'' EXIT
        export HOME="$root/home" TMPDIR="$root/tmp" FELAN_AGENT_DIR="$root/rt/agent" FELAN_DAEMON_FIXTURE_HOST_IO=1
        mkdir -m 700 -p "$HOME" "$TMPDIR" "$FELAN_AGENT_DIR"
        namespace=cli-$(printf %s "$root/rt" | sha256sum | cut -c1-32)
        target=$(printf '\''{"kind":"isolated","directory":"%s/rt","namespaceId":"%s"}'\'' "$root" "$namespace")
        timeout -k 5s 90s /out/felan-daemon "$target" --foreground >"$root/daemon.log" 2>&1 &
        daemon=$!
        for ((i=0; i<150; i++)); do
            [[ ! -S $root/rt/runtime/ipc.sock ]] || break
            if ! kill -0 "$daemon" 2>/dev/null; then cat "$root/daemon.log" >&2; exit 1; fi
            sleep 0.2
        done
        if [[ ! -S $root/rt/runtime/ipc.sock ]]; then cat "$root/daemon.log" >&2; exit 1; fi
        timeout -k 5s 30s /out/felan daemon status --json --daemon-runtime "$root/rt"
        echo "Linux TLS smoke: both binaries ran without libssl3 and without a certificate bundle."
    '
