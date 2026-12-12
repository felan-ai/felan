#!/bin/bash
# Every gate of the port on one commit, one stage after the other. See README.md beside this file.
# STAGES="perf static" runs a subset. Per-stage logs go to FELAN_VERIFY_OUT, default /tmp/felan-verify.
set -u
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/tmp/felan-rust-target/parent} CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
M=$(cd "$(dirname "$0")/../../.." && pwd -P)
O=${FELAN_VERIFY_OUT:-/tmp/felan-verify}; mkdir -p "$O"
C=$O/felan; D=$O/felan-daemon
STAGES=${STAGES:-"build perf static tools session extra cli acp tmux package linux"}
wait_gone() { for i in $(seq 1 "$2"); do /bin/ps -axww -o command= | /usr/bin/grep -v grep | /usr/bin/grep -q "$1" || return 0; sleep 15; done; return 1; }
load() { sysctl -n vm.loadavg; }
has() { case " $STAGES " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
cd $M
H=$(/usr/bin/git rev-parse HEAD)
failed=""
# rep CODE LABEL [TEXT]: prints the exit code of a check and remembers a failure for the last line and the exit code.
rep() { local e=$1 label=$2; [ $e = 0 ] || failed="$failed [$label]"; echo "$label exit $e${3:+ $3}"; }
echo "== head $H $(date '+%F %T') dirty files: $(/usr/bin/git status --short | wc -l | tr -d ' ') stages: $STAGES"

if has build; then
  cd $M
  echo "== build $(date +%T)"
  /opt/homebrew/bin/cargo build --release -p felan-cli -p felan-daemon-bin 2>&1 | tail -1
  cp $CARGO_TARGET_DIR/release/felan $C && cp $CARGO_TARGET_DIR/release/felan-daemon $D || exit 1
  echo "$H" > $O/built-from
  for b in $C $D; do printf "%s %s bytes links: " $(basename $b) $(stat -f %z $b); otool -L $b | tail -n +2 | awk '{print $1}' | tr '\n' ' '; echo; done
  $C --version
fi
cd $M
test "$(cat $O/built-from 2>/dev/null)" = "$H" || { echo "binaries in $O are not from $H"; exit 1; }

if has perf; then
  wait_gone "perf-compare/run.mjs" 240; wait_gone "client-perf/run.mjs" 240
  rm -rf migration/tools/perf-compare/results/verify migration/tools/client-perf/results/verify
  echo "== daemon performance $(date +%T) load $(load)"
  node migration/tools/perf-compare/run.mjs --rust $D --out verify > $O/perf-daemon.log 2>&1; rep $? perf-compare "load $(load)"
  echo "== client performance $(date +%T) load $(load)"
  node migration/tools/client-perf/run.mjs --rust-client $C --rust-daemon $D --client-commit $H --daemon-commit $H --out verify > $O/perf-client.log 2>&1; rep $? client-perf "load $(load)"
  /usr/bin/grep -E "^Round|workloads completed|: " $O/perf-client.log | /usr/bin/grep -v "ExperimentalWarning\|trace-warnings" | tail -14 | cut -c1-200
fi

if has static; then
  cd $M
  echo "== format $(date +%T)"; cargo-fmt fmt --all --check > $O/fmt.log 2>&1 && echo FMT_OK || { failed="$failed [format]"; echo "FMT_DIFF $(/usr/bin/grep -c '^Diff in' $O/fmt.log)"; }
  echo "== lint $(date +%T)"; cargo-clippy clippy --workspace --all-targets -- -D warnings > $O/clippy.log 2>&1; rep $? clippy
  echo "== tests $(date +%T)"; /opt/homebrew/bin/cargo test --workspace > $O/test.log 2>&1; rep $? test
  /usr/bin/grep -E "^test result" $O/test.log | awk '{p+=$4; f+=$6; i+=$8} END {print "passed", p, "failed", f, "ignored", i}'
  /usr/bin/grep -E "FAILED|panicked|^error" $O/test.log | head -12 | cut -c1-220
  # The migration feature turns on the tests that run the original under Node and compare with it.
  echo "== lint with the migration feature $(date +%T)"; cargo-clippy clippy --workspace --all-targets --features migration -- -D warnings > $O/clippy-migration.log 2>&1; rep $? clippy
  echo "== tests with the migration feature $(date +%T)"; /opt/homebrew/bin/cargo test --workspace --no-fail-fast --features migration > $O/test-migration.log 2>&1; rep $? test
  /usr/bin/grep -E "^test result" $O/test-migration.log | awk '{p+=$4; f+=$6; i+=$8} END {print "passed", p, "failed", f, "ignored", i}'
  /usr/bin/grep -E "FAILED|panicked|^error" $O/test-migration.log | head -12 | cut -c1-220
  cd $M
fi

if has tools; then
  echo "== tool tests $(date +%T)"
  # counts LABEL COMMAND: runs node --test, prints its counts and remembers a run that has a failed test or no count.
  counts() { local label=$1 out; shift; out=$("$@" 2>&1 | /usr/bin/grep -E "^# (pass|fail|skipped)" | tr '\n' ' '); echo "$label: $out"; case "$out" in *"# fail 0 "*) ;; *) failed="$failed [$label]";; esac; }
  for t in migration/tools/*/*.test.mjs packaging/*.test.mjs; do counts $t node --test $t; done
  for d in $D ts; do FELAN_TEST_DAEMON=$d counts "live-process tests, $(basename $d) daemon" node --test migration/tools/session-compare/live-process.test.mjs; done
  # The branch is public. README.md beside this file lists the ten files that may name the home directory.
  echo "tracked files that name the home directory or this machine: $(/usr/bin/git grep -l -e "$HOME" -e "$(scutil --get LocalHostName)" -e "Mac\.localdomain" -- . | wc -l | tr -d ' ') (10 are known)"
fi

if has session; then
  K12=k12-classifier-error,k12-classifier-offered,k12-classifier-unavailable,k12-image-list,k12-image-offered
  for side in rust ts; do
    echo "== session recordings, $side daemon $(date +%T) load $(load)"
    total=0
    for h in m1 k4 k4-title k7 k7b k8 packaged k9 k12 k16 k18 k15 k19 k20; do
      wait_gone "session-compare/run.mjs\|session-cases/" 240
      if [ $side = rust ]; then a="--daemon-cmd $D"; else a="--daemon ts"; fi
      if [ $h = m1 ]; then node migration/tools/session-compare/run.mjs compare $a > $O/session-$side-$h.log 2>&1
      elif [ $h = k12 ]; then FELAN_COMPARE_HOST=k12 FELAN_COMPARE_ONLY=$K12 node migration/tools/session-compare/run.mjs compare $a > $O/session-$side-$h.log 2>&1
      elif [ $h = k18 ]; then FELAN_COMPARE_HOST=k18 PI_OFFLINE=1 node migration/tools/session-compare/run.mjs compare $a > $O/session-$side-$h.log 2>&1
      elif [ $h = k15 ] || [ $h = k19 ] || [ $h = k20 ]; then node migration/session-cases/$h/record.mjs compare $a > $O/session-$side-$h.log 2>&1
      else FELAN_COMPARE_HOST=$h node migration/tools/session-compare/run.mjs compare $a > $O/session-$side-$h.log 2>&1; fi
      e=$?; n=$(/usr/bin/grep -c ' matched$' $O/session-$side-$h.log); total=$((total+n))
      [ $e = 0 ] || failed="$failed [session $side $h]"
      echo "$side $h exit $e matched $n"
    done
    echo "$side daemon total matched $total"
  done
fi

if has extra; then
  # Cases that a catalog cannot express and that have a runner of their own. Each compares against a recording of the original.
  echo "== cases with their own runner $(date +%T) load $(load)"
  xfail=0
  x() { local name=$1; shift
    wait_gone "session-compare/run.mjs\|session-cases/\|cases/record-\|cli-compare/run.mjs\|cli-cases/restart\|acp-compare/run.mjs\|acp-cases/live-history\|tui-compare" 240
    "$@" > $O/extra-$name.log 2>&1; local e=$?; [ $e = 0 ] || xfail=$((xfail+1))
    echo "$name: exit $e :: $(/usr/bin/grep -v '^$' $O/extra-$name.log | tail -1 | cut -c1-110)"; }
  R="--only control-only --only active --only lost --only refused --only force --only no-hold"
  T="--scenario relaunch --scenario refused --scenario no-hold"
  x session-directory-ts node crates/felan-daemon/cases/record-session-directory.mjs compare --daemon ts
  x session-directory-rust node crates/felan-daemon/cases/record-session-directory.mjs compare --daemon-cmd $D
  x execution-pages-ts node crates/felan-daemon/cases/record-execution-pages.mjs compare --daemon ts
  x bash-cap-ts node migration/session-cases/k15/record-bash-foreground-cap.mjs compare --daemon ts
  x bash-cap-rust node migration/session-cases/k15/record-bash-foreground-cap.mjs compare --daemon-cmd $D
  x antigravity-ts node migration/session-cases/scenarios-packaged/antigravity/record.mjs
  x antigravity-rust node migration/session-cases/scenarios-packaged/antigravity/record.mjs --daemon-cmd=$D
  x claude-code-worker-ts node migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs
  x claude-code-worker-rust node migration/session-cases/scenarios-packaged/claude-code-worker/record.mjs --daemon-cmd=$D
  x restart-cli-ts-daemon node migration/cli-cases/restart/run.mjs compare $R --client-cmd $C
  x restart-cli-rust-daemon node migration/cli-cases/restart/run.mjs compare $R --client-cmd $C --daemon-cmd $D
  x restart-tui-ts-daemon node migration/tools/tui-compare/scenarios/restart/run.mjs compare $T --client-cmd $C
  x restart-tui-rust-daemon node migration/tools/tui-compare/scenarios/restart/run.mjs compare $T --client-cmd $C --daemon-cmd $D
  x acp-live-history-ts-daemon node migration/acp-cases/live-history/run.mjs compare $C ts
  x acp-live-history-rust-daemon node migration/acp-cases/live-history/run.mjs compare $C $D
  x acp-live-history-ts-client node migration/acp-cases/live-history/run.mjs compare ts $D
  x tui-history-root-ts-daemon node migration/tools/tui-compare/scenarios/history/run.mjs compare $C ts
  x tui-history-root-rust-daemon node migration/tools/tui-compare/scenarios/history/run.mjs compare $C $D
  x tui-logs-ts-daemon env FELAN_TUI_RUST_CLIENT=$C node migration/tools/tui-compare/scenarios/logs/run.mjs --clients ts,rust --pair ts,ts
  x tui-logs-own-daemon env FELAN_TUI_RUST_CLIENT=$C node migration/tools/tui-compare/scenarios/logs/run.mjs --clients ts,rust --pair ts,rust
  # One recorded flow each, with a recorder of its own under session-cases.
  for n in k33 k37; do
    x $n-ts node migration/session-cases/$n/record.mjs compare --daemon ts
    x $n-rust node migration/session-cases/$n/record.mjs compare --daemon-cmd $D
  done
  x store-reopen-ts node migration/session-cases/store-reopen/run.mjs compare --daemon ts
  x store-reopen-rust node migration/session-cases/store-reopen/run.mjs compare --daemon-cmd $D
  for n in restored-reads restored-powerline k40 k42 k44 k45 k46 k46e k48; do
    x $n-ts node migration/session-cases/$n/record.mjs compare ts
    x $n-rust node migration/session-cases/$n/record.mjs compare $D
  done
  x k42-lifecycle-ts node migration/session-cases/k42/lifecycle.mjs compare ts
  x k42-lifecycle-rust node migration/session-cases/k42/lifecycle.mjs compare $D
  x pf3i-ts node migration/session-cases/pf3i/record.mjs compare ts
  x pf3i-rust node migration/session-cases/pf3i/record.mjs compare $D 1
  x pf3i-rust-4-threads node migration/session-cases/pf3i/record.mjs compare $D 4
  /opt/homebrew/bin/cargo build --locked -p felan-tls --features websocket --example tls-probe > $O/tls-probe-build.log 2>&1
  x tls-probe packaging/tls.sh $CARGO_TARGET_DIR/debug/examples/tls-probe native
  [ $xfail = 0 ] || failed="$failed [cases with their own runner: $xfail]"
  echo "cases with their own runner: $xfail failed"
fi

if has cli; then
  echo "== command line $(date +%T) load $(load)"
  wait_gone "cli-compare/run.mjs" 240
  node migration/tools/cli-compare/run.mjs compare --client-cmd $C --daemon ts > $O/cli-ts.log 2>&1; rep $? "cli, ts daemon:" ":: $(tail -1 $O/cli-ts.log | cut -c1-100)"
  node migration/tools/cli-compare/run.mjs compare --client-cmd $C --daemon-cmd $D > $O/cli-rust.log 2>&1; rep $? "cli, rust daemon:" ":: $(tail -1 $O/cli-rust.log | cut -c1-100)"
fi

if has acp; then
  echo "== acp $(date +%T) load $(load)"
  wait_gone "acp-compare/run.mjs" 240
  node migration/tools/acp-compare/run.mjs compare --client-cmd $C --daemon ts > $O/acp-ts.log 2>&1; rep $? "acp, ts daemon:" ":: $(tail -1 $O/acp-ts.log | cut -c1-100)"
  node migration/tools/acp-compare/run.mjs compare --client-cmd $C --daemon-cmd $D > $O/acp-rust.log 2>&1; rep $? "acp, rust daemon:" ":: $(tail -1 $O/acp-rust.log | cut -c1-100)"
fi

if has tmux; then
  echo "== tmux $(date +%T) load $(load)"
  export FELAN_TUI_RUST_CLIENT=$C
  tm() { local name=$1 pair=$2 daemon=$3; shift 3
    wait_gone "tui-compare/run.mjs" 240
    local log=$O/tmux-$name-$daemon.log
    FELAN_TUI_RUST_DAEMON=$([ $daemon = own ] && echo self || echo $D) node migration/tools/tui-compare/run.mjs "$@" --clients ts,rust --pair $pair > $log 2>&1; local e=$?
    [ $e = 0 ] || failed="$failed [tmux $name $daemon]"
    echo "tmux $name, rust client, $daemon daemon: exit $e PASS $(/usr/bin/grep -c '^PASS' $log) FAIL $(/usr/bin/grep -c '^FAIL' $log) at $(date +%T) load $(load)"; }
  # ts: the Rust client on the TypeScript daemon. own: the Rust client starts the daemon from its own executable.
  for daemon in ts own; do
    pair=$([ $daemon = ts ] && echo ts,ts || echo ts,rust)
    tm m1 $pair $daemon
    tm k4 $pair $daemon --host-config migration/session-cases/tui/host.k4.json
    tm packaged $pair $daemon --host-config apps/felan/src/host.json
  done
fi

if has package; then
  echo "== package for this machine $(date +%T) load $(load)"
  out=$(mktemp -d /tmp/felan-artifacts.XXXXXXXX)
  T=aarch64-apple-darwin
  FELAN_MACOS_CACHE_SEED="$HOME/.cargo" packaging/build.sh "$H" $T baseline "$out" > $O/package-build.log 2>&1; rep $? build
  packaging/links.sh $T "$out/$T/baseline/felan" > $O/package-links.log 2>&1; rep $? links ":: $(tail -1 $O/package-links.log | cut -c1-160)"
  V=$(node -p "require('./apps/felan/package.json').version")
  main=$(packaging/pack.mjs $V "$out" main 2>$O/package-pack.log); platform=$(packaging/pack.mjs $V "$out" $T "$out/$T/baseline/felan" 2>>$O/package-pack.log)
  echo "packed: $(basename "$main") $(stat -f %z "$main" 2>/dev/null) bytes, $(basename "$platform") $(stat -f %z "$platform" 2>/dev/null) bytes"
  packaging/install.sh $T "$main" "$platform" > $O/package-install.log 2>&1; rep $? install ":: $(tail -1 $O/package-install.log | cut -c1-160)"
  packaging/check.sh local > $O/package-check.log 2>&1; rep $? check
  rm -rf -- "$out"
fi

if has linux; then
  echo "== linux $(date +%T) load $(load)"
  migration/tools/linux-check/run.sh all > $O/linux.log 2>&1; rep $? linux-check
  /usr/bin/grep -E "matched|passing|failing|Linux pair|smoke|exit" $O/linux.log | tail -30 | cut -c1-200
fi
echo "== done $(date '+%F %T') load $(load)"
[ -z "$failed" ] || { echo "== failed:$failed"; exit 1; }
