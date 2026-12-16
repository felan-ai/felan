#!/usr/bin/env bash
set -euo pipefail

image=felan-linux-check:rust1.100.0-node22.23.4
cache=felan-linux-check-cargo
cache_path=${CARGO_TARGET_DIR:-/tmp/felan-rust-target/l0}
smoke_image=felan-linux-check:amd64-smoke
cross_target=x86_64-unknown-linux-gnu
hosts=(m1 k4 k4-title k7 k7b k8 k9 packaged k12 k16 k18 k19 k20)
k20_cases=queued-image-switch,discretestack-overlay,cloudflare-workers-ai,cloudflare-ai-gateway

snapshot_paths() {
    git ls-files --deduplicate -z --cached --others --exclude-standard
    git -C original ls-files -z | while IFS= read -r -d '' path; do printf 'original/%s\0' "$path"; done
}

snapshot() {
    while IFS= read -r -d '' path; do
        case "/$path/" in
            */node_modules/* | */dist/* | */target/* | */.git/* | */.env/* | */.env.*/* | */.npmrc/*) continue ;;
        esac
        if [[ -f /source/$path || -L /source/$path ]]; then
            printf '%s\0' "$path"
        fi
    done | tar -C /source --null --no-recursion -T - -cf - | tar -xf -
    printf 'Snapshot regular files SHA256: '
    find . -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum
    sha256sum Cargo.lock
    source_times
}

# Cargo decides by file times whether a cached build is current. The copy keeps the times of the
# checkout, so a cache that another checkout filled later looks newer than a changed file. Each file
# gets the time at which the cache first saw its content.
source_times() {
    node -e 'const fs = require("fs"), crypto = require("crypto"), path = require("path");
        const manifest = process.argv[1], now = Date.now() / 1000, next = {};
        let previous = {}, changed = 0;
        try { previous = JSON.parse(fs.readFileSync(manifest, "utf8")); } catch (error) { if (error.code !== "ENOENT") throw error; }
        const walk = (dir) => {
            for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
                const file = path.join(dir, entry.name);
                if (entry.isDirectory()) walk(file);
                if (!entry.isFile()) continue;
                const digest = crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
                const known = previous[file];
                const time = known && known[0] === digest ? known[1] : now;
                if (time === now) changed += 1;
                fs.utimesSync(file, time, time);
                next[file] = [digest, time];
            }
        };
        walk(".");
        fs.writeFileSync(`${manifest}.tmp`, JSON.stringify(next));
        fs.renameSync(`${manifest}.tmp`, manifest);
        console.log(`Source times: ${changed} of ${Object.keys(next).length} files are new to the build cache.`);
    ' "$cache_path/.source-times.json"
}

isolated_home() {
    run_dir=$(mktemp -d /tmp/felan-linux-check.XXXXXXXX)
    export HOME="$run_dir/home" TMPDIR="$run_dir/tmp" FELAN_AGENT_DIR="$run_dir/agent"
    export PI_CODING_AGENT_DIR="$FELAN_AGENT_DIR" FELAN_DAEMON_FIXTURE_HOST_IO=1
    export XDG_CONFIG_HOME="$run_dir/config" XDG_CACHE_HOME="$run_dir/cache"
    export XDG_DATA_HOME="$run_dir/data" XDG_RUNTIME_DIR="$run_dir/runtime"
    mkdir -m 700 "$HOME" "$TMPDIR" "$FELAN_AGENT_DIR" "$XDG_CONFIG_HOME" \
        "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR"
}

timed() {
    local label=$1 started=$SECONDS status=0
    shift
    "$@" || status=$?
    printf '\nLinux check time %s: %ss, exit %s\n' "$label" "$((SECONDS - started))" "$status"
    return "$status"
}

test_group() {
    local label=$1 log=$2 wip=$3
    shift 3
    printf '\n== %s ==\n' "$label"
    if "$@" 2>&1 | tee "$log"; then return 0; fi
    if grep -Fq 'error: could not compile ' "$log" && grep -q '^error\[E[0-9]' "$log"; then
        printf 'Retrying the build once after two minutes on the same snapshot: %s\n' "$label"
        sleep 120
        if "$@" 2>&1 | tee "$log"; then return 0; fi
        if [[ -n $wip ]] && grep -Fq "error: could not compile \`$wip\`" "$log" && grep -q '^error\[E[0-9]' "$log"; then
            printf 'SKIP %s: compiler error in a named work-in-progress crate\n' "$wip"
            return 2
        fi
    fi
    return 1
}

test_crates() {
    cargo metadata --offline --locked --no-deps --format-version 1 >"$run_dir/metadata.json" || return 1
    node -e 'const p = require(process.argv[1]);
      for (const name of p.packages.map(({name}) => name).sort()) console.log(name)' \
        "$run_dir/metadata.json" >"$run_dir/crates" || return 1
    local pkg result total=0 passed=0 failed=0 skipped=0
    local -a cargo_test=(cargo test --offline --locked --no-fail-fast --jobs "$LINUX_CHECK_JOBS")
    local -a requested=() wip=() exclusions=()
    read -ra requested <<<"$LINUX_CHECK_WIP"
    for pkg in "${requested[@]}"; do
        if ! grep -Fxq -- "$pkg" "$run_dir/crates"; then
            printf 'Unknown work-in-progress crate: %s\n' "$pkg" >&2
            return 1
        fi
    done
    while IFS= read -r pkg; do
        total=$((total + 1))
        if [[ " ${requested[*]} " == *" $pkg "* ]]; then
            wip+=("$pkg")
            exclusions+=(--exclude "$pkg")
        fi
    done <"$run_dir/crates"
    printf '\nWorkspace crates: %s selected together, %s named work-in-progress\n' "$((total - ${#wip[@]}))" "${#wip[@]}"
    export RUST_TEST_THREADS=2
    if ((total > ${#wip[@]})); then
        if test_group 'cargo test --workspace' "$run_dir/workspace.log" '' "${cargo_test[@]}" --workspace "${exclusions[@]}"; then
            passed=$((passed + 1))
        else
            failed=$((failed + 1))
        fi
    fi
    for pkg in "${wip[@]}"; do
        if test_group "cargo test -p $pkg" "$run_dir/$pkg.log" "$pkg" "${cargo_test[@]}" -p "$pkg"; then
            passed=$((passed + 1))
        else
            result=$?
            if ((result == 2)); then skipped=$((skipped + 1)); else failed=$((failed + 1)); fi
        fi
    done
    printf '\nRust test groups: %s passed, %s failed, %s skipped\n' "$passed" "$failed" "$skipped"
    awk '/^test result:/ { passed += $4; failed += $6; ignored += $8 }
         END { printf "Rust tests: %d passed, %d failed, %d ignored\n", passed, failed, ignored }' "$run_dir"/*.log
    ((failed == 0))
}

build_daemon() {
    local label=$1
    shift
    printf '\n== %s daemon release build ==\n' "$label"
    (cd /work && cargo build --offline --locked --release --jobs "$LINUX_CHECK_JOBS" -p felan-daemon-bin "$@")
}

compare_captures() {
    node --input-type=module - "$1" "$k20_cases" "${hosts[@]}" <<'JS'
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { differences } from './migration/tools/session-compare/normalize.mjs';

const [root, k20, ...hosts] = process.argv.slice(2);
const base = 'migration/session-cases';
const declared = JSON.parse(readFileSync(join(base, 'declared-differences.json'), 'utf8'));
function artifacts(dir) {
  return Object.fromEntries(readdirSync(dir, {recursive: true, withFileTypes: true})
    .filter(entry => entry.isFile()).sort((a, b) => {
      const x = join(a.parentPath, a.name), y = join(b.parentPath, b.name);
      return x < y ? -1 : x > y ? 1 : 0;
    }).map(entry => {
      const path = join(entry.parentPath, entry.name);
      return [relative(dir, path), readFileSync(path, 'utf8')];
    }));
}
for (const host of hosts) {
  let matched = 0, differed = 0, missing = 0;
  const refs = join(base, host === 'k20' ? 'k20/reference' : host === 'm1' ? 'reference' : `reference-${host}`);
  const names = host === 'k20' ? k20.split(',')
    : readdirSync(refs, {withFileTypes: true}).filter(entry => entry.isDirectory()).map(entry => entry.name).sort();
  for (const name of names) {
    const ts = join(root, 'ts', host, name), rust = join(root, 'rust', host, name);
    if (!existsSync(ts) || !existsSync(rust)) {
      console.log(`Linux pair ${host}/${name}: capture missing (${!existsSync(ts) ? 'TypeScript' : 'Rust'})`);
      missing++;
      continue;
    }
    const original = artifacts(ts), port = artifacts(rust);
    const diff = differences(original, port, declared, new Set());
    if (diff.length) {
      console.log(`Linux pair ${host}/${name}:\n${diff.join('\n')}`);
      if (diff.some(line => line.startsWith('server-frames.jsonl:'))) {
        const frames = files => files['server-frames.jsonl'].trimEnd().split('\n');
        const a = frames(original), b = frames(port);
        if (a.length !== b.length) {
          const [more, less, side] = a.length > b.length ? [a, b, 'TypeScript'] : [b, a, 'Rust'];
          for (const raw of more.slice(less.length)) {
            const { frame } = JSON.parse(raw);
            console.log(`  ${side} tail: ${frame.rev ?? '-'} ${frame.change?.type ?? frame.outcome ?? 'other'} ${frame.change?.id ?? ''}`.trimEnd());
          }
        }
      }
      differed++;
    } else matched++;
  }
  console.log(`Linux pair ${host}: ${matched} matched, ${differed} differed, ${missing} missing`);
  if (differed || missing) process.exitCode = 1;
}
JS
}

compare_host() {
    local kind=$1 host=$2 pass_dir=$3 ref recorded runner status=0 slot=${FELAN_COMPARE_SLOT:-2}
    local -a args=(--daemon ts) selected=()
    if [[ $kind == rust ]]; then
        args=(--daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon")
        slot=${FELAN_COMPARE_SLOT:-1}
    fi
    printf '\n== %s session comparison: %s ==\n' "$kind" "$host"
    ref=migration/session-cases/reference
    if [[ $host != m1 ]]; then ref="$ref-$host"; fi
    runner=migration/tools/session-compare/run.mjs
    if [[ $host == k19 || $host == k20 ]]; then runner="migration/session-cases/$host/record.mjs"; fi
    if [[ $host == k20 ]]; then
        IFS=, read -ra selected <<<"$k20_cases"
        recorded=${#selected[@]}
    else
        recorded=$(find "$ref" -mindepth 1 -maxdepth 1 -type d | wc -l)
    fi
    local log="$pass_dir/$kind-$host.log"
    FELAN_COMPARE_SLOT="$slot" FELAN_COMPARE_HOST="$host" FELAN_COMPARE_KEEP="$pass_dir/captures/$kind/$host" \
        FELAN_COMPARE_ONLY= \
        node "$runner" compare "${args[@]}" "${selected[@]}" 2>&1 | tee "$log" || status=1
    awk -v kind="$kind" -v host="$host" -v recorded="$recorded" '
        /^[a-z0-9-]+ matched$/ { matched++ }
        /^normalization:/ { next }
        /^[a-z0-9-]+:/ { failed++ }
        END { printf "%s %s: %d recorded, %d matched, %d failed, %d not reported\n",
            kind, host, recorded, matched, failed, recorded - matched - failed }' "$log"
    return "$status"
}

compare_sessions() {
    local rust_ready=$1 pass_dir=$2 host rust_pid ts_pid status=0
    mkdir -p "$pass_dir"
    if [[ $rust_ready != 1 ]]; then
        echo 'Rust session comparisons did not run: native release build failed.'
        status=1
    fi
    for host in "${hosts[@]}"; do
        if [[ $rust_ready == 1 && -z ${FELAN_COMPARE_SLOT:-} && $host != k9 && $host != k16 && $host != k18 ]]; then
            timed "rust session $host" compare_host rust "$host" "$pass_dir" >"$pass_dir/rust-$host.output" 2>&1 &
            rust_pid=$!
            timed "ts session $host" compare_host ts "$host" "$pass_dir" >"$pass_dir/ts-$host.output" 2>&1 &
            ts_pid=$!
            wait "$rust_pid" || status=1
            wait "$ts_pid" || status=1
            cat "$pass_dir/rust-$host.output" "$pass_dir/ts-$host.output"
        else
            if [[ $rust_ready == 1 ]]; then timed "rust session $host" compare_host rust "$host" "$pass_dir" || status=1; fi
            timed "ts session $host" compare_host ts "$host" "$pass_dir" || status=1
        fi
    done
    if [[ $rust_ready == 1 ]]; then timed 'Linux capture pairs' compare_captures "$pass_dir/captures" || status=1; fi
    return "$status"
}

checks() {
    local mode=$1 ts_installed=$2 ts_ready=0 rust_ready=0 status=0 pass
    isolated_home
    if [[ $ts_installed == 1 ]]; then
        printf '\n== Build the TypeScript copy ==\n'
        if timed 'TypeScript build' bash -ec 'cd /work/original; exec pnpm build'; then ts_ready=1; else status=1; fi
    fi
    if [[ $mode == all || $mode == tests ]]; then timed 'Rust workspace tests' test_crates || status=1; fi
    if [[ $mode == all || $mode == compare || $mode == release ]]; then
        if timed 'arm64 release build' build_daemon 'arm64'; then rust_ready=1; else status=1; fi
    fi
    if [[ $mode == all || $mode == compare ]]; then
        if [[ $ts_ready == 1 ]]; then
            for ((pass = 1; pass <= LINUX_CHECK_REPEATS; pass++)); do
                printf '\n== Session comparison pass %s of %s ==\n' "$pass" "$LINUX_CHECK_REPEATS"
                timed "session comparison pass $pass" compare_sessions "$rust_ready" "$run_dir/pass-$pass" || status=1
            done
        else
            echo 'Session comparisons did not run: the TypeScript copy is not built.'
            status=1
        fi
    fi
    return "$status"
}

smoke() {
    docker run --rm --init --name "$container" --platform linux/amd64 --network none \
        --user 1000:1000 --mount "type=volume,source=$cache,target=$cache_path,readonly" \
        "$smoke_image" bash -euc '
            test "$(uname -m)" = x86_64
            root=$(mktemp -d /tmp/felan-linux-check.XXXXXXXX)
            export HOME="$root/home" FELAN_AGENT_DIR="$root/rt/agent" TMPDIR="$root/tmp"
            mkdir -p "$HOME" "$FELAN_AGENT_DIR" "$TMPDIR"
            target=$(printf '\''{"kind":"production","directory":"%s/rt"}'\'' "$root")
            status=0
            timeout 15 "$1" "$target" --foreground > "$root/stdout" 2> "$root/stderr" || status=$?
            cat "$root/stderr"
            test "$status" = 1
            test "$(cat "$root/stderr")" = "Felan daemon could not start. Inspect its private runtime diagnostics."
            test ! -s "$root/stdout"
            test ! -e "$root/rt/runtime"
            test ! -e "$root/coordinator"
            echo "amd64 smoke: production target refused (exit $status), no runtime or coordinator created."
        ' bash "$cache_path/$cross_target/release/felan-daemon"
}

run_container() {
    local network=$1
    shift
    docker run --rm --init --name "$container" --platform linux/arm64 --network "$network" \
        --mount "type=volume,source=$copy,target=/work" \
        --mount "type=volume,source=$cache,target=$cache_path" \
        -e LINUX_CHECK_JOBS -e LINUX_CHECK_WIP -e LINUX_CHECK_REPEATS -e FELAN_COMPARE_SLOT \
        -e CARGO_TARGET_DIR="$cache_path" -e CARGO_HOME="$cache_path/cargo-home" "$image" bash /usr/local/bin/linux-check "$@"
}

usage() {
    echo "Usage: $0 [all|tests|release|amd64|compare [host ...]]" >&2
    exit 2
}

if [[ ${1:-} == _* && (! -f /.dockerenv || $PWD != /work || $0 != /usr/local/bin/linux-check) ]]; then
    echo 'Internal commands run only in the Linux check container.' >&2
    exit 2
fi
case ${1:-all} in
    _snapshot)
        snapshot
        exit
        ;;
    _fetch)
        isolated_home
        exec cargo fetch
        ;;
    _install)
        isolated_home
        cd /work/original
        exec pnpm install --frozen-lockfile --config.auto-install-peers=false --config.engine-strict=true \
            --registry=https://registry.npmjs.org/ --reporter=append-only
        ;;
    _checks)
        hosts=("${@:4}")
        checks "$2" "$3"
        exit
        ;;
    _cross)
        isolated_home
        build_daemon 'amd64' --target "$cross_target"
        exit
        ;;
    all | tests | release | compare | amd64) mode=${1:-all} ;;
    *) usage ;;
esac
if (($# > 1)); then
    [[ $mode == compare ]] || usage
    for host in "${@:2}"; do
        if [[ ! $host =~ ^[a-z0-9-]+$ || " ${hosts[*]} " != *" $host "* ]]; then
            printf 'Unknown session host: %s\n' "$host" >&2
            usage
        fi
    done
    hosts=("${@:2}")
fi

export LINUX_CHECK_JOBS=${FELAN_LINUX_CHECK_JOBS:-2}
export LINUX_CHECK_WIP=${FELAN_LINUX_CHECK_WIP:-}
export LINUX_CHECK_REPEATS=${FELAN_LINUX_CHECK_REPEATS:-1}
if [[ ! $LINUX_CHECK_JOBS =~ ^[1-9][0-9]*$ ]]; then
    echo 'FELAN_LINUX_CHECK_JOBS must be a positive integer.' >&2
    exit 2
fi
if [[ ! $LINUX_CHECK_REPEATS =~ ^[1-9][0-9]*$ ]]; then
    echo 'FELAN_LINUX_CHECK_REPEATS must be a positive integer.' >&2
    exit 2
fi
tool=$(cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$tool/../../.."
node migration/tools/original/setup.mjs check
if [[ $mode == all || $mode == compare ]]; then
    if [[ -n $(git status --porcelain --untracked-files=all -- ':(glob)migration/session-cases/reference*/**' 'migration/session-cases/k20/reference') ]]; then
        if [[ ${FELAN_LINUX_CHECK_DIRTY_REFERENCES:-} != 1 ]]; then
            echo 'Session comparison requires committed references unless FELAN_LINUX_CHECK_DIRTY_REFERENCES=1.' >&2
            exit 1
        fi
        echo 'Comparing against references from the worktree, including uncommitted changes.'
    fi
fi
total_started=$SECONDS
timed 'arm64 image' docker build --platform linux/arm64 --tag "$image" "$tool"
docker volume create "$cache" >/dev/null
copy=$(docker volume create)
container="felan-linux-check-${copy:0:12}"
cleanup() {
    local status=$?
    trap - EXIT
    docker rm -f "$container" >/dev/null 2>&1 || true
    docker volume rm "$copy" >/dev/null
    printf '\nLinux check time total: %ss, exit %s\n' "$((SECONDS - total_started))" "$status"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf '\nWorktree commit: '
git rev-parse HEAD
printf 'Worktree status before copy:\n'
git status --short --untracked-files=normal
snapshot_paths |
    timed 'source snapshot' docker run --rm --init --name "$container" --platform linux/arm64 --network none -i \
        --mount "type=bind,source=$PWD,target=/source,readonly" \
        --mount "type=volume,source=$copy,target=/work" \
        --mount "type=volume,source=$cache,target=$cache_path" \
        "$image" bash /usr/local/bin/linux-check _snapshot

status=0 ts_installed=0
timed 'Cargo fetch' run_container bridge _fetch || status=1
if [[ $mode == all || $mode == tests || $mode == compare ]]; then
    if timed 'TypeScript install' run_container bridge _install; then ts_installed=1; else status=1; fi
fi
if [[ $mode != amd64 ]]; then run_container none _checks "$mode" "$ts_installed" "${hosts[@]}" || status=1; fi
if [[ $mode == all || $mode == amd64 ]]; then
    if timed 'amd64 release build' run_container none _cross; then
        timed 'amd64 image' docker build --platform linux/amd64 --target smoke --tag "$smoke_image" "$tool" && timed 'amd64 smoke' smoke || status=1
    else
        echo 'amd64 smoke did not run: cross-build failed.'
        status=1
    fi
fi
exit "$status"
