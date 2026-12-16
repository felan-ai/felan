#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 ]]; then echo 'Usage: links.sh <target> <binary>' >&2; exit 2; fi
here=$(cd "$(dirname "$0")" && pwd -P)
target=$1
binary=$(cd "$(dirname "$2")" && pwd -P)/$(basename "$2")
case "$target" in
  aarch64-apple-darwin|x86_64-apple-darwin)
    expected=arm64
    if [[ $target == x86_64-* ]]; then expected=x86_64; fi
    [[ $(lipo -archs "$binary") == "$expected" ]] || { echo 'Wrong Mach-O architecture.' >&2; exit 1; }
    dylibs=$(otool -L "$binary" | awk 'NR > 1 {print $1}')
    min_os=$(vtool -show-build "$binary" | awk '$1 == "minos" {print $2}')
    [[ $min_os == 11.0 ]] || { echo "Expected macOS deployment target 11.0, found $min_os" >&2; exit 1; }
    printf 'macOS deployment target: %s\nDynamic libraries:\n%s\n' "$min_os" "$dylibs"
    while IFS= read -r lib; do
      case "$lib" in
        /usr/lib/libSystem.B.dylib|/usr/lib/libc++.1.dylib|/usr/lib/libiconv.2.dylib|/usr/lib/libresolv.9.dylib|\
        /System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation|\
        /System/Library/Frameworks/Security.framework/Versions/A/Security|\
        /System/Library/Frameworks/SystemConfiguration.framework/Versions/A/SystemConfiguration) ;;
        # The voice helper inside the executable: the audio devices, the event tap of the voice key, and their runtime.
        /usr/lib/libobjc.A.dylib|\
        /System/Library/Frameworks/Foundation.framework/Versions/C/Foundation|\
        /System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio|\
        /System/Library/Frameworks/AudioToolbox.framework/Versions/A/AudioToolbox|\
        /System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics|\
        /System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices) ;;
        *) echo "Unexpected dynamic library: $lib" >&2; exit 1 ;;
      esac
    done <<<"$dylibs"
    ;;
  aarch64-unknown-linux-gnu|x86_64-unknown-linux-gnu)
    platform=arm64
    machine=AArch64
    if [[ $target == x86_64-* ]]; then platform=amd64; machine='Advanced Micro Devices X86-64'; fi
    builder=${FELAN_LINUX_BUILDER:-felan-linux-check:rust1.100.0-node22.23.4}
    image=$("$here/linux-smoke-image.sh" "$platform")
    elf=$(docker run --rm --platform linux/arm64 --network none -v "$binary:/felan:ro" "$builder" readelf -h -V /felan)
    [[ $(awk -F ': *' '/Machine:/ {print $2}' <<<"$elf") == "$machine" ]] || { echo 'Wrong ELF architecture.' >&2; exit 1; }
    min_glibc=$(awk '/Name: GLIBC_[0-9]/ {for (i=1; i<NF; ++i) if ($i=="Name:" && $(i+1) ~ /^GLIBC_[0-9]/) print substr($(i+1),7)}' <<<"$elf" \
      | awk -F. '{printf "%03d%03d%03d %s\n",$1,$2,$3,$0}' | LC_ALL=C sort | tail -n 1 | awk '{print $2}')
    [[ -n $min_glibc ]] || { echo 'No versioned glibc imports found.' >&2; exit 1; }
    awk -v v="$min_glibc" 'BEGIN {split(v,n,"."); exit !(n[1]==2 && (n[2]<36 || (n[2]==36 && !n[3])))}' \
      || { echo "glibc $min_glibc exceeds the 2.36 build floor." >&2; exit 1; }
    dylibs=$(docker run --rm --platform "linux/$platform" --network none -v "$binary:/felan:ro" "$image" ldd /felan)
    printf 'Required glibc symbol version: %s\nDynamic libraries:\n%s\n' "$min_glibc" "$dylibs"
    while read -r lib arrow path _; do
      if [[ $arrow == '=>' && $path != /lib/* && $path != /lib64/* && $path != /usr/lib/* ]]; then
        echo "Library did not resolve to a system path: $lib $path" >&2; exit 1
      fi
      if [[ $lib == /* && $lib != /lib/* && $lib != /lib64/* && $lib != /usr/lib/* ]]; then
        echo "Library did not resolve to a system path: $lib" >&2; exit 1
      fi
      case "${lib##*/}" in
        ld-linux-aarch64.so.1|ld-linux-x86-64.so.2|linux-vdso.so.1|libgcc_s.so.1|libstdc++.so.6|\
        libc.so.6|libm.so.6|librt.so.1|libdl.so.2|libpthread.so.0) ;;
        *) echo "Unexpected dynamic library: $lib" >&2; exit 1 ;;
      esac
    done <<<"$dylibs"
    ;;
  *) echo "Unsupported target: $target" >&2; exit 2 ;;
esac
