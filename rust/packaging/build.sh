#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
  echo 'Usage: build.sh <commit> <target> <baseline|thin|fat|abort> <output-directory>' >&2
  exit 2
fi
here=$(cd "$(dirname "$0")" && pwd -P)
repo=$(git -C "$here" rev-parse --show-toplevel)
commit=$(git -C "$repo" rev-parse --verify "$1^{commit}")
target=$2
profile=$3
out=$(cd "$4" && pwd -P)
case "$out" in /tmp/*|/private/tmp/*) ;; *) echo 'Use a fresh output directory under /tmp.' >&2; exit 2 ;; esac
case "$target" in
  aarch64-apple-darwin|x86_64-apple-darwin|aarch64-unknown-linux-gnu|x86_64-unknown-linux-gnu) ;;
  *) echo "Unsupported target: $target" >&2; exit 2 ;;
esac
case "$profile" in baseline|thin|fat|abort) ;; *) echo "Unsupported profile: $profile" >&2; exit 2 ;; esac
work=$(mktemp -d /tmp/felan-build.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/source"
git -C "$repo" archive "$commit" | tar -xf - -C "$work/source"
artifact="$out/$target/$profile"
mkdir -p "$out/$target"
mkdir "$artifact"
export CARGO_TARGET_DIR=/tmp/felan-rust-target/e1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
export MACOSX_DEPLOYMENT_TARGET=11.0
build() {
  cd "$1/rust"
  export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
  if [[ ${FELAN_OPENSSL_STATIC:-0} == 1 ]]; then
    case "$2" in
      aarch64-unknown-linux-gnu) export OPENSSL_LIB_DIR=/usr/lib/aarch64-linux-gnu ;;
      x86_64-unknown-linux-gnu) export OPENSSL_LIB_DIR=/usr/lib/x86_64-linux-gnu ;;
      *) echo 'The static OpenSSL probe is Linux-only.' >&2; return 2 ;;
    esac
    export OPENSSL_STATIC=1 OPENSSL_INCLUDE_DIR=/usr/include
  fi
  case "$3" in
    baseline) export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_PANIC=unwind ;;
    thin) export CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_PANIC=unwind ;;
    fat) export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_PANIC=unwind ;;
    abort) export CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_PANIC=abort ;;
  esac
  local -a lock=()
  if [[ ${FELAN_LOCKED:-1} == 1 ]]; then lock=(--locked); fi
  cp Cargo.lock "$4/input.lock"
  TIMEFORMAT=$'real %R\nuser %U\nsys %S'
  time "${FELAN_CARGO:-cargo}" build ${lock[@]+"${lock[@]}"} --release -p felan-cli --bin felan \
    --target "$2" --jobs "${FELAN_BUILD_JOBS:-2}"
  if ! diff -u "$4/input.lock" Cargo.lock >"$4/lock.diff"; then
    echo 'Cargo updated the scratch lockfile. See lock.diff.' >&2
  fi
  rm "$4/input.lock"
  "${FELAN_CARGO:-cargo}" tree -p felan-cli --locked --target "$2" --edges normal,build --prefix none --format '{p}|{l}' \
    | node "$5/licenses.mjs" "$4/cargo-licenses"
  cp "$CARGO_TARGET_DIR/$2/release/felan" "$4/felan"
}
case "$target" in
  *-apple-darwin)
    [[ $(uname -s) == Darwin ]] || { echo 'macOS builds need a macOS host.' >&2; exit 2; }
    export CARGO_HOME="$CARGO_TARGET_DIR/cargo-home"
    # The Rust toolchain's objcopy looks for libLLVM under rustlib, but rustup installs it under lib.
    rust_lib=$("${RUSTC:-rustc}" --print sysroot)/lib
    export DYLD_FALLBACK_LIBRARY_PATH="$rust_lib${DYLD_FALLBACK_LIBRARY_PATH:+:$DYLD_FALLBACK_LIBRARY_PATH}"
    mkdir -p "$CARGO_TARGET_DIR"
    if [[ -n ${FELAN_MACOS_CACHE_SEED:-} && ! -d $CARGO_HOME/registry ]]; then
      mkdir -p "$CARGO_HOME"
      cp -R "$FELAN_MACOS_CACHE_SEED/registry" "$CARGO_HOME/"
    fi
    build "$work/source" "$target" "$profile" "$artifact" "$here" 2>&1 | tee "$artifact/build.log"
    ;;
  *-linux-gnu)
    image=${FELAN_LINUX_BUILDER:-felan-linux-check:rust1.100.0-node22.23.4}
    if ! docker image inspect "$image" >/dev/null 2>&1; then
      docker build --platform linux/arm64 -t "$image" "$work/source/rust/tools/linux-check"
    fi
    linux_cache=${FELAN_LINUX_CACHE:-"$CARGO_TARGET_DIR/linux"}
    if [[ $linux_cache == /* ]]; then mkdir -p "$linux_cache"; fi
    flags=()
    if [[ ${FELAN_CARGO_OFFLINE:-0} == 1 ]]; then
      flags+=(--network none -e CARGO_NET_OFFLINE=true)
    fi
    if [[ -n ${FELAN_LINUX_CACHE_SEED:-} ]]; then
      flags+=(-v "$FELAN_LINUX_CACHE_SEED:/seed:ro")
    fi
    docker run --rm --platform linux/arm64 ${flags[@]+"${flags[@]}"} \
      -u "$(id -u):$(id -g)" -e HOME=/tmp -e CARGO_TARGET_DIR=/tmp/felan-rust-target/e1 \
      -e CARGO_HOME=/tmp/felan-rust-target/e1/cargo-home -e FELAN_BUILD_JOBS=2 \
      -e FELAN_LOCKED -e FELAN_OPENSSL_STATIC \
      -v "$work/source:/work" -v "$linux_cache:/tmp/felan-rust-target/e1" \
      -v "$artifact:/artifact" -v "$here:/packaging:ro" "$image" bash -o pipefail -ec "$(declare -f build)
        if [[ -d /seed/cargo-home/registry && ! -d \$CARGO_HOME/registry ]]; then
          mkdir -p \"\$CARGO_HOME\"; cp -R /seed/cargo-home/registry \"\$CARGO_HOME/\";
        fi
        build /work \"\$1\" \"\$2\" /artifact /packaging" bash "$target" "$profile" 2>&1 | tee "$artifact/build.log"
    ;;
esac
printf '%s\t%s\t%s\t%s\n' "$commit" "$target" "$profile" "$(wc -c < "$artifact/felan" | tr -d ' ')" | tee "$artifact/build.tsv"
