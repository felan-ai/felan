#!/usr/bin/env bash
set -euo pipefail

root=$(mktemp -d /tmp/felan-windows-wine.XXXXXXXX)
export WINEDEBUG=-all RUST_TEST_THREADS=2 CI=1 FELAN_DAEMON_FIXTURE_HOST_IO=1
export FELAN_AGENT_DIR="Z:${root//\//\\}\\agent" PI_CODING_AGENT_DIR="Z:${root//\//\\}\\agent"
mkdir -m 700 "$root/agent"
trap '/usr/lib/wine/wineserver -k || true; timeout 10 /usr/lib/wine/wineserver -w || true; rm -rf -- "$root"' EXIT
wine=(/usr/lib/wine/wine64)

[[ -s /work/wine-tests.tsv ]] || {
    echo 'No Windows unit-test executables to run.'
    exit 1
}
printf '\n== Wine probe ==\n'
"${wine[@]}" --version
IFS=$'\t' read -r _ _ probe </work/wine-tests.tsv
if ! WINEDEBUG=+loaddll timeout --kill-after=5 45 "${wine[@]}" "$probe" --list >"$root/probe" 2>&1; then
    tail -30 "$root/probe"
    exit 1
fi

passed=0 failed=0
while IFS=$'\t' read -r package directory executable; do
    printf '\n== Wine %s %s ==\n' "$package" "${executable##*/}"
    if (cd -- "$directory" && timeout --kill-after=5 90 "${wine[@]}" "$executable") 2>&1 | tee -a "$root/results"; then
        passed=$((passed + 1))
    else
        failed=$((failed + 1))
    fi
done </work/wine-tests.tsv
printf '\nWine test executables: %s passed, %s failed\n' "$passed" "$failed"
awk '/^test result:/ { passed += $4; failed += $6; ignored += $8 }
    END { printf "Wine tests: %d passed, %d failed, %d ignored\n", passed, failed, ignored }' "$root/results"
((failed == 0))
