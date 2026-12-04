#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 0 ]]; then echo 'Usage: tls.sh' >&2; exit 2; fi
here=$(cd "$(dirname "$0")" && pwd -P)
image=${FELAN_LINUX_BUILDER:-felan-linux-check:rust1.100.0-node22.23.4}
work=$(mktemp -d /tmp/felan-tls.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
cp -R "$here/tls/." "$work"
mkdir -p "$work/bin" "$work/target"
flags=()
if [[ -n ${FELAN_LINUX_CACHE_SEED:-} ]]; then flags+=(-v "$FELAN_LINUX_CACHE_SEED:/seed:ro"); fi
docker run --rm --platform linux/arm64 -u "$(id -u):$(id -g)" ${flags[@]+"${flags[@]}"} \
  -e HOME=/tmp -e CARGO_HOME=/work/target/cargo-home -e CARGO_TARGET_DIR=/tmp/felan-rust-target/e1 \
  -e CARGO_INCREMENTAL=0 -e CARGO_PROFILE_DEV_DEBUG=0 -e CARGO_PROFILE_RELEASE_LTO=thin \
  -e CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 -e CARGO_PROFILE_RELEASE_STRIP=symbols \
  -v "$work:/work" -v "$work/target:/tmp/felan-rust-target/e1" "$image" bash -ec '
    if [[ -d /seed/cargo-home/registry ]]; then
      mkdir -p "$CARGO_HOME"; cp -R /seed/cargo-home/registry "$CARGO_HOME/";
    fi
    TIMEFORMAT="build wall seconds: %R"
    time cargo build --jobs 2 -p felan-tls-probe --release --no-default-features --features native
    cp "$CARGO_TARGET_DIR/release/felan-tls-probe" bin/system-openssl
    OPENSSL_STATIC=1 OPENSSL_LIB_DIR=/usr/lib/aarch64-linux-gnu OPENSSL_INCLUDE_DIR=/usr/include \
      cargo build --jobs 2 -p felan-tls-probe --release --no-default-features --features native
    cp "$CARGO_TARGET_DIR/release/felan-tls-probe" bin/static-openssl
    time cargo build --jobs 2 -p felan-tls-probe --release --no-default-features --features ring
    cp "$CARGO_TARGET_DIR/release/felan-tls-probe" bin/rustls-ring
  '
docker run --rm --platform linux/arm64 --network none -u "$(id -u):$(id -g)" \
  -v "$work:/work:ro" "$image" bash -ec '
    for file in /work/bin/*; do wc -c "$file"; ldd "$file"; done
    fixture=$(mktemp -d /tmp/felan-tls.XXXXXXXX)
    trap '\''rm -rf -- "$fixture"'\'' EXIT
    node /work/measure.mjs "$fixture" /work/bin/*
  '
