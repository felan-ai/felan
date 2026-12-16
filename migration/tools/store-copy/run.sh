#!/usr/bin/env bash
set -euo pipefail
umask 077

usage() {
    echo 'Usage: run.sh COPY --output /tmp/NEW-DIRECTORY [--timeout SECONDS] [--keep-cache] [--keep-volumes] [--limit SESSIONS] [--only RUN,RUN] [--show SESSION VIEW]' >&2
    echo '       run.sh --pristine-from PREFIX [--take RUN=PREFIX] --output /tmp/NEW-DIRECTORY [the options above]' >&2
    echo '       run.sh --synthetic --output /tmp/NEW-DIRECTORY [--timeout SECONDS] [--keep-volumes] [--show SESSION VIEW]' >&2
    echo '       run.sh --reuse PREFIX --output /tmp/NEW-DIRECTORY [--current-tool] [--show SESSION VIEW [--at POINTER]]' >&2
    echo '       --pace MILLISECONDS waits that long after each session, so that a fast daemon does not hold every session loaded at once.' >&2
    echo '       --rust-env NAME=VALUE sets a variable for the Rust daemon only, for an experiment. The report names it.' >&2
    echo '       --rejection-sample prints the raw message of the first rejection of each code and class, on standard error.' >&2
    echo '       run.sh --remove PREFIX' >&2
    exit 2
}

image=felan-linux-check:rust1.100.0-node22.23.4
cache=felan-linux-check-cargo
cache_path=${CARGO_TARGET_DIR:-/tmp/felan-rust-target/l0}
program=/work/migration/tools/store-copy/container.mjs
input= output= synthetic=0 timeout=300 keep_cache=0 keep_volumes=0 reuse= remove= pristine_from= limit= only=
taken=()
rust_env=()
pace=0
sample=0
current_tool=0
at=
selected=()
while (($#)); do
    case $1 in
        --output) (($# >= 2)) || usage; output=$2; shift ;;
        --timeout) (($# >= 2)) || usage; timeout=$2; shift ;;
        --keep-cache) keep_cache=1 ;;
        --keep-volumes) keep_volumes=1 ;;
        --reuse) (($# >= 2)) || usage; reuse=$2; keep_volumes=1; shift ;;
        --remove) (($# >= 2)) || usage; remove=$2; shift ;;
        --pristine-from) (($# >= 2)) || usage; pristine_from=$2; shift ;;
        --limit) (($# >= 2)) || usage; limit=$2; shift ;;
        --only) (($# >= 2)) || usage; only=$2; shift ;;
        --take) (($# >= 2)) || usage; taken+=("$2"); shift ;;
        --rust-env) (($# >= 2)) || usage; rust_env+=("$2"); shift ;;
        --pace) (($# >= 2)) || usage; pace=$2; shift ;;
        --rejection-sample) sample=1 ;;
        --current-tool) current_tool=1 ;;
        --at) (($# >= 2)) || usage; at=$2; shift ;;
        --show) (($# >= 3)) || usage; selected=("$2" "$3"); shift 2 ;;
        --synthetic) synthetic=1 ;;
        -*) usage ;;
        *) [[ -z $input ]] || usage; input=$1 ;;
    esac
    shift
done
[[ $timeout =~ ^[1-9][0-9]{0,4}$ ]] && ((timeout <= 86400)) || usage
kept='^felan-store-copy-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
if [[ -n $remove ]]; then
    # Removes the volumes that a run with --keep-volumes left. They hold the copied store.
    [[ $remove =~ $kept && -z $input && -z $output && -z $reuse ]] || usage
    docker volume ls -q --filter "name=$remove-" | while read -r volume; do docker volume rm "$volume" >/dev/null; done
    [[ -z $(docker volume ls -q --filter "name=$remove-") ]] || exit 2
    exit 0
fi
[[ -z $limit || $limit =~ ^[1-9][0-9]{0,6}$ ]] || usage
[[ $pace =~ ^[0-9]{1,6}$ ]] || usage
[[ -z $only || $only =~ ^[a-z0-9,-]+$ ]] || usage
for pair in ${taken[@]+"${taken[@]}"}; do [[ ${pair%%=*} =~ ^[a-z0-9-]+$ && ${pair#*=} =~ $kept ]] || usage; done
for pair in ${rust_env[@]+"${rust_env[@]}"}; do [[ $pair =~ ^[A-Z_][A-Z0-9_]*=[A-Za-z0-9_.:,/-]*$ ]] || usage; done
if [[ -n $reuse ]]; then [[ $reuse =~ $kept && -z $input && ( -z $pristine_from || $pristine_from =~ $kept ) ]] && ((!synthetic)) || usage
elif [[ -n $pristine_from ]]; then [[ $pristine_from =~ $kept && -z $input ]] && ((!synthetic)) || usage
elif ((synthetic)); then [[ -z $input ]] || usage; else [[ -n $input ]] || usage; fi
((!current_tool)) || [[ -n $reuse ]] || usage
if [[ -n $at ]]; then [[ ${#selected[@]} -eq 2 && $at =~ ^(\.|(/[A-Za-z0-9~_.-]+)+)$ ]] || usage; selected+=("$at"); fi
[[ $output == /* && ! -e $output && ! -L $output ]] || usage
name=$(basename -- "$output")
[[ $name != . && $name != .. && $name != / ]] || usage
parent=$(cd -- "$(dirname -- "$output")" && pwd -P) || usage
tmp=$(cd /tmp && pwd -P)
[[ $parent == "$tmp" || $parent == "$tmp/"* ]] || usage
output=$parent/$name
if [[ -n $input ]]; then
    input=$(cd -- "$input" && pwd -P) || usage
    home=$(cd -- "$HOME" && pwd -P) || usage
    for protected in "$home/.felan" "$home/.felan-rust-trial"; do
        [[ $input != "$protected" && $input != "$protected/"* && $protected != "$input/"* && $input != / ]] || usage
    done
    [[ $output != "$input/"* ]] || usage
fi
mkdir -m 700 -- "$output" || exit 2

root=$(cd -- "$(dirname -- "$0")/../../.." && pwd -P)
cd -- "$root"
prefix=${reuse:-felan-store-copy-$(uuidgen | tr '[:upper:]' '[:lower:]')}
container=$prefix-run
volumes=()
cleanup() {
    local status=$?
    trap - EXIT
    docker rm -f "$container" >/dev/null 2>&1 || :
    if ((keep_volumes)); then
        echo "Volumes kept under the prefix $prefix. They hold the copied store. Remove them with: run.sh --remove $prefix" >&2
    elif ((${#volumes[@]})); then docker volume rm "${volumes[@]}" >/dev/null 2>&1 || status=2; fi
    if [[ ! -s $output/report.md ]]; then
        printf '# Production store comparison\n\nThe comparison could not run.\n' >"$output/report.md"
        status=2
    fi
    ((status <= 2)) || status=2
    exit "$status"
}
trap cleanup EXIT
trap 'exit 2' INT TERM

wait_for_checks() {
    local active
    while :; do
        active=$(/bin/ps -Ao comm,args | awk '$1 ~ /(^|\/)(node|bash|sh)$/ && $0 ~ "(session-compare/run[.]mjs|cli-compare/run[.]mjs|acp-compare/run[.]mjs|tui-compare/run[.]mjs|verify/run[.]sh|linux-check/run[.]sh)"')
        if [[ -z $active && -z $(docker ps --filter name=felan-linux-check- --format '{{.Names}}') ]]; then break; fi
        sleep 5
    done
}

new_volume() {
    docker volume create "$prefix-$1" >/dev/null
    volumes+=("$prefix-$1")
}

base_run=(--rm --init --name "$container" --platform linux/arm64 -e FELAN_COMPARE_SLOT \
    -e CARGO_TARGET_DIR="$cache_path" -e CARGO_HOME="$cache_path/cargo-home")
mount_work="type=volume,source=$prefix-work,target=/work"
mount_cache="type=volume,source=$cache,target=$cache_path"
networkless=("${base_run[@]}" --network none --user 0:0 --cap-drop ALL --cap-add CHOWN --cap-add DAC_OVERRIDE --cap-add FOWNER --cap-add KILL --cap-add SETUID --cap-add SETGID --security-opt no-new-privileges)
private_run() {
    wait_for_checks
    docker run "${networkless[@]}" --mount "$mount_work,readonly" "$@"
}

runs=(pristine ts-1 rust-1 ts-after-ts ts-after-rust rust-after-ts)
mode=plain
# The volume that holds a run: this run's own, or with --take the one of an earlier run that kept its volumes.
volume_of() {
    local name=$1 pair
    if [[ $name == pristine ]]; then echo "$pristine"; return; fi
    for pair in ${taken[@]+"${taken[@]}"}; do
        if [[ ${pair%%=*} == "$name" ]]; then echo "${pair#*=}-$name"; return; fi
    done
    echo "$prefix-$name"
}
pristine=${pristine_from:-$prefix}-pristine
if [[ -n $reuse ]]; then
    docker volume inspect "$pristine" >/dev/null 2>&1 || { echo "No kept volume $pristine" >&2; exit 2; }
    for name in work "${runs[@]:1}"; do docker volume inspect "$prefix-$name" >/dev/null 2>&1 || { echo "No kept volume $prefix-$name" >&2; exit 2; }; done
    if docker volume inspect "$prefix-ts-planted" >/dev/null 2>&1; then mode=planted; runs+=(planted ts-planted); fi
    docker volume rm "$prefix-report" >/dev/null 2>&1 || :
    if ((current_tool)); then
        # The kept volume holds the tool as it was when the runs were made. The records it compares do not change.
        docker run "${networkless[@]}" --mount "$mount_work" --mount "type=bind,source=$root/migration/tools/store-copy,target=/tool,readonly" \
            "$image" bash -ec 'cp /tool/*.mjs /work/migration/tools/store-copy/' >&2
    fi
else
node migration/tools/original/setup.mjs check
wait_for_checks
docker build --platform linux/arm64 --tag "$image" migration/tools/linux-check >&2
docker volume create "$cache" >/dev/null
new_volume work
{
    git ls-files --deduplicate -z --cached --others --exclude-standard
    git -C original ls-files -z | while IFS= read -r -d '' path; do printf 'original/%s\0' "$path"; done
} |
    docker run "${base_run[@]}" --network none -i --mount "type=bind,source=$PWD,target=/source,readonly" \
        --mount "$mount_work" --mount "$mount_cache" "$image" bash /usr/local/bin/linux-check _snapshot >&2
wait_for_checks
docker run "${base_run[@]}" --network bridge --mount "$mount_work" --mount "$mount_cache" "$image" bash -ec '
    bash /usr/local/bin/linux-check _fetch
    bash /usr/local/bin/linux-check _install
' >&2
wait_for_checks
docker run "${base_run[@]}" --network none --mount "$mount_work" --mount "$mount_cache" "$image" bash -ec '
    (cd /work/original && pnpm build)
    cargo build --offline --locked --release --jobs 2 -p felan-daemon-bin --features production-target
    install -m 755 "$CARGO_TARGET_DIR/release/felan-daemon" /work/felan-daemon
' >&2

if [[ -n $pristine_from ]]; then
    docker volume inspect "$pristine" >/dev/null 2>&1 || { echo "No kept volume $pristine" >&2; exit 2; }
else
    new_volume pristine
fi
mount_pristine="type=volume,source=$pristine,target=/out"
unpack='chmod 700 /out; install -d -m 700 /out/store; tar -x --no-same-owner --keep-old-files -C /out/store; chown -hR 1000:1000 /out/store'
if [[ -n $pristine_from ]]; then
    :
elif ((synthetic)); then
    private_run --mount "$mount_pristine" "$image" bash -euo pipefail -c '
        install -d -o 1000 -g 1000 -m 700 /home/store-fixture
        runuser -u checker -- env HOME=/home/store-fixture node /work/migration/tools/store-copy/synthetic.mjs /home/store-fixture/.felan >&2
        tar -c -C /home/store-fixture/.felan . | bash -euc "$1"
    ' bash "$unpack" >&2
else
    exclusions=(--exclude '.env' --exclude '.env.*')
    if ((!keep_cache)); then
        exclusions+=(--exclude './storage/agent/codebase-memory' --exclude './npm/*/node_modules/.cache' --exclude './npm/node_modules/.cache')
    fi
    # The working directories that session rows name and that exist on this machine. The log is copied with the
    # database, so rows that are not in the main file yet count as well.
    scratch=$(mktemp -d /tmp/felan-store-copy-meta.XXXXXX)
    cp "$input/daemon-control/control.sqlite" "$scratch/" && { cp "$input/daemon-control/control.sqlite-wal" "$scratch/" 2>/dev/null || :; }
    list='let s = ""; process.stdin.on("data", d => s += d).on("end", () => process.stdout.write(JSON.stringify(s.split("\0").filter(Boolean))))'
    existing=$(sqlite3 "$scratch/control.sqlite" "select distinct json_extract(data, '\$.cwd') from sessions" | while IFS= read -r cwd; do
        if [[ -d $cwd ]]; then printf '%s\0' "$cwd"; fi
    done | node -e "$list")
    # The extension files that session profiles name and that exist on this machine. Only their existence is read.
    extensions=$(sqlite3 "$scratch/control.sqlite" "select distinct e.value from sessions, json_each(json_extract(sessions.data, '\$.profile.extensionPaths')) e" | while IFS= read -r file; do
        if [[ -f $file ]]; then printf '%s\0' "$file"; fi
    done | node -e "$list")
    rm -rf "$scratch"
    [[ $existing == \[* && $extensions == \[* ]] || { echo 'Could not read the working directories of the copy.' >&2; exit 2; }
    COPYFILE_DISABLE=1 tar -c -f - "${exclusions[@]}" -C "$input" . 2>/dev/null |
        private_run -i -e "EXISTING_DIRECTORIES=$existing" -e "EXISTING_EXTENSIONS=$extensions" --mount "$mount_pristine" "$image" bash -euc "$unpack"'; printf %s "$EXISTING_DIRECTORIES" > /out/existing-directories.json; printf %s "$EXISTING_EXTENSIONS" > /out/existing-extension-files.json' >/dev/null 2>&1
fi
[[ -n $pristine_from ]] || private_run --mount "$mount_pristine" "$image" node "$program" baseline

run_one() {
    local name=$1 base=$2 kind=$3 persist=${4:-discard}
    local source
    source=$(volume_of "$base")
    if [[ $(volume_of "$name") != "$prefix-$name" ]]; then
        docker volume inspect "$(volume_of "$name")" >/dev/null 2>&1 || { echo "No kept volume for $name" >&2; return 1; }
        return 0
    fi
    [[ -z $only || ,$only, == *,$name,* ]] || return 1
    private_run -e "RUST_DAEMON_ENV=${rust_env[*]-}" -e "SESSION_PACE_MS=$pace" -e "REJECTION_SAMPLE=$sample" --mount "type=volume,source=$source,target=/base,readonly" \
        --mount "type=volume,source=$prefix-$name,target=/out" "$image" bash -euc \
        'chmod 700 /out; exec node "$@"' bash "$program" run "$kind" "$((timeout * 1000))" "$persist" $limit
}

for name in "${runs[@]:1}"; do new_volume "$name"; done
ts_ready=0 rust_ready=0
if run_one ts-1 pristine ts preserve; then ts_ready=1; fi
if run_one rust-1 pristine rust preserve; then rust_ready=1; fi
if ((ts_ready)); then run_one ts-after-ts ts-1 ts || :; fi
if ((rust_ready)); then run_one ts-after-rust rust-1 ts || :; fi
if ((ts_ready)); then run_one rust-after-ts ts-1 rust || :; fi

if ((synthetic)); then
    mode=planted
    new_volume planted
    new_volume ts-planted
    runs+=(planted ts-planted)
    if private_run --mount "type=volume,source=$pristine,target=/base,readonly" \
        --mount "type=volume,source=$prefix-planted,target=/out" "$image" bash -euc '
        chmod 700 /out; cp -a --reflink=auto /base/store /out/store
        node /work/migration/tools/store-copy/plant.mjs /out/store
        exec node "$1" baseline
    ' bash "$program"; then
        run_one ts-planted planted ts || :
    fi
fi

fi

new_volume report
mount_report="type=volume,source=$prefix-report,target=/out"
mounts=()
for name in "${runs[@]}"; do
    mounts+=(--mount "type=volume,source=$(volume_of "$name"),target=/inputs/$name,readonly")
done
status=0
private_run --mount "$mount_report" "${mounts[@]}" "$image" node "$program" compare "$mode" ${selected[@]+"${selected[@]}"} || status=$?
private_run --mount "$mount_report,readonly" "$image" bash -euc '
    cd /out
    shopt -s nullglob
    tar -cf - report.md *.digests.jsonl *.timing.jsonl *.run.json
' | tar -xf - -C "$output"
if ((synthetic)); then
    printf '\nThe input was generated in the networkless container. No host store was read.\n' >>"$output/report.md"
else
    printf '\nThe input archive excluded `.env` and `.env.*` at any depth.\n' >>"$output/report.md"
    if ((!keep_cache)); then
        printf '\nCache exclusions were `storage/agent/codebase-memory` and `npm/**/node_modules/.cache`.\n' >>"$output/report.md"
    fi
fi
exit "$status"
