import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

const script = readFileSync(new URL('./run.sh', import.meta.url), 'utf8');
const entry = script.indexOf('\nif [[ ${1:-} == _*');
assert.ok(entry > 0, 'Linux check command dispatcher not found');
const helpers = script.slice(0, entry);

test('a missing original fails before Docker starts instead of skipping comparisons', () => {
  const root = mkdtempSync('/tmp/felan-linux-check-preflight.');
  try {
    const tool = join(root, 'migration/tools/linux-check');
    const originalTool = join(root, 'migration/tools/original');
    mkdirSync(tool, { recursive: true });
    mkdirSync(originalTool);
    writeFileSync(join(tool, 'run.sh'), script);
    writeFileSync(join(originalTool, 'setup.mjs'), readFileSync(new URL('../original/setup.mjs', import.meta.url)));
    writeFileSync(join(root, 'migration/ORIGINAL'), `${'0'.repeat(40)}\n`);
    const result = spawnSync('bash', ['-c', 'docker() { echo "Docker must not start"; exit 99; }; export -f docker; bash "$1" compare', 'bash', join(tool, 'run.sh')], {
      cwd: root, encoding: 'utf8', timeout: 20_000,
      env: { ...process.env, FELAN_COMPARE_SLOT: '9' },
    });
    assert.ifError(result.error);
    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stderr, /original\/ is missing/);
    assert.doesNotMatch(result.stdout + result.stderr, /Docker must not start|SKIP/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

function run(body, env = {}) {
  const root = mkdtempSync('/tmp/felan-linux-check-test.');
  try {
    writeFileSync(join(root, 'packages.json'), JSON.stringify({ packages: [{ name: 'stable' }, { name: 'wip' }] }));
    for (const host of ['m1', 'k9', 'k16', 'k18', 'k19']) {
      mkdirSync(join(root, 'migration/session-cases', host === 'm1' ? 'reference' : `reference-${host}`, 'case'), { recursive: true });
    }
    const result = spawnSync('bash', ['-c', `${helpers}\n${body}`], {
      cwd: root,
      encoding: 'utf8',
      timeout: 20_000,
      env: { ...process.env, FELAN_COMPARE_SLOT: '9', LINUX_CHECK_JOBS: '2', LINUX_CHECK_WIP: '', CARGO_TARGET_DIR: '/tmp/unused', run_dir: root, ...env },
    });
    assert.ifError(result.error);
    const read = name => {
      try { return readFileSync(join(root, name), 'utf8'); }
      catch (error) { if (error.code === 'ENOENT') return ''; throw error; }
    };
    return { ...result, calls: read('calls'), sleeps: read('sleeps'), events: read('events'), paths: read('paths').split('\0').filter(Boolean) };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const cargoStub = `
cargo() {
    if [[ $1 == metadata ]]; then cat "$run_dir/packages.json"; return; fi
    printf '%s\n' "$*" >>"$run_dir/calls"
    case "$*" in
        *--workspace*)
            if [[ \${STUB_MODE:-} == workspace-test-failure ]]; then
                echo 'test result: FAILED. 1 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.01s'
                return 1
            fi
            echo 'test result: ok. 4 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.01s'
            ;;
        *'-p wip')
            if [[ \${STUB_MODE:-} == compiler-error || \${STUB_MODE:-} == dependency-error ]]; then
                echo 'error[E0308]: mismatched types'
                printf 'error: could not compile \x60%s\x60 (lib test) due to 1 previous error\n' "\${STUB_ERROR_CRATE:-wip}"
                return 1
            fi
            echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'
            return 1
            ;;
    esac
}
sleep() { printf '%s\n' "$*" >>"$run_dir/sleeps"; }
test_crates
`;

test('the snapshot includes tracked original files but not its untracked builds or dependencies', () => {
  const result = run(`
git init -q
printf 'original/\\n' >.gitignore
printf 'port' >Cargo.toml
git add .gitignore Cargo.toml
mkdir original
git -C original init -q
mkdir -p original/apps/felan original/node_modules original/apps/felan/dist
printf 'manifest' >original/apps/felan/package.json
git -C original add apps/felan/package.json
printf 'built' >original/apps/felan/dist/cli.js
printf 'installed' >original/node_modules/dependency.js
snapshot_paths >paths
`);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.paths.filter(path => path.startsWith('original/')).join('\n'), 'original/apps/felan/package.json');
  assert.ok(result.paths.includes('Cargo.toml'));
});

test('workspace tests use one locked, offline invocation with no fail-fast and two test threads', () => {
  const result = run(`${cargoStub}\nprintf 'threads=%s\n' "$RUST_TEST_THREADS"`);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.calls, 'test --offline --locked --no-fail-fast --jobs 2 --workspace\n');
  assert.match(result.stdout, /Rust tests: 4 passed, 0 failed, 2 ignored/);
  assert.match(result.stdout, /threads=2/);
});

test('named work-in-progress compiler errors skip only that crate after the build retry', () => {
  const result = run(cargoStub, { LINUX_CHECK_WIP: 'wip wip', STUB_MODE: 'compiler-error' });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.calls.split('\n').filter(Boolean).length, 3);
  assert.match(result.calls, /--workspace --exclude wip\n/);
  assert.equal(result.sleeps, '120\n');
  assert.match(result.stdout, /error\[E0308\]: mismatched types/);
  assert.match(result.stdout, /SKIP wip: compiler error in a named work-in-progress crate/);
  assert.match(result.stdout, /Rust test groups: 1 passed, 0 failed, 1 skipped/);
});

test('a dependency compiler error is not a work-in-progress skip', () => {
  const result = run(cargoStub, { LINUX_CHECK_WIP: 'wip', STUB_MODE: 'dependency-error', STUB_ERROR_CRATE: 'stable' });
  assert.equal(result.status, 1);
  assert.doesNotMatch(result.stdout, /SKIP /);
  assert.match(result.stdout, /Rust test groups: 1 passed, 1 failed, 0 skipped/);
});

test('a named work-in-progress test failure stays a failure without a retry', () => {
  const result = run(cargoStub, { LINUX_CHECK_WIP: 'wip', STUB_MODE: 'test-failure' });
  assert.equal(result.status, 1);
  assert.equal(result.sleeps, '');
  assert.match(result.stdout, /Rust tests: 4 passed, 1 failed, 2 ignored/);
  assert.doesNotMatch(result.stdout, /SKIP /);
});

test('workspace test failures keep their diagnostics and counts without a retry', () => {
  const result = run(cargoStub, { STUB_MODE: 'workspace-test-failure' });
  assert.equal(result.status, 1);
  assert.equal(result.calls.split('\n').filter(Boolean).length, 1);
  assert.equal(result.sleeps, '');
  assert.match(result.stdout, /test result: FAILED/);
  assert.match(result.stdout, /Rust tests: 1 passed, 1 failed, 2 ignored/);
});

test('unknown work-in-progress names fail before tests start', () => {
  const result = run(cargoStub, { LINUX_CHECK_WIP: 'unknown' });
  assert.equal(result.status, 1);
  assert.equal(result.calls, '');
  assert.match(result.stderr, /Unknown work-in-progress crate: unknown/);
});

const compareStub = `
node() {
    local host=$FELAN_COMPARE_HOST kind=ts other=rust
    if [[ $* == *--daemon-cmd* ]]; then kind=rust; other=ts; fi
    printf 'start %s %s %s\n' "$kind" "$host" "$FELAN_COMPARE_SLOT" >>"$run_dir/events"
    printf '%s %s %s\n' "$kind" "$host" "$*" >>"$run_dir/calls"
    touch "$run_dir/active-$kind" "$run_dir/started-$host-$kind"
    test ! -e "$run_dir/active-$other" || return 7
    sleep 0.05
    rm "$run_dir/active-$kind"
    printf 'end %s %s %s\n' "$kind" "$host" "$FELAN_COMPARE_SLOT" >>"$run_dir/events"
    if [[ \${STUB_FAIL_HOST:-} == "$host" && $kind == ts ]]; then echo 'case: selected failure'; return 1; fi
    echo 'case matched'
}
compare_captures() { echo pair >>"$run_dir/events"; }
hosts=(m1 k9 k16 k18 k19 k20)
compare_sessions 1 "$run_dir/pass"
`;

test('an explicit comparison slot serializes both daemon sides for every host', () => {
  const result = run(compareStub);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  const events = result.events.trim().split('\n');
  for (const host of ['m1', 'k9', 'k16', 'k18', 'k19', 'k20']) {
    assert.deepEqual(events.filter(line => line.split(' ')[2] === host), [
      `start rust ${host} 9`, `end rust ${host} 9`, `start ts ${host} 9`, `end ts ${host} 9`,
    ]);
  }
  assert.equal(events.at(-1), 'pair');
  assert.match(result.calls, /rust k19 migration\/session-cases\/k19\/record\.mjs compare --daemon-cmd/);
  assert.match(result.calls, /ts k20 migration\/session-cases\/k20\/record\.mjs compare --daemon ts queued-image-switch discretestack-overlay cloudflare-workers-ai cloudflare-ai-gateway/);
  assert.match(result.stdout, /Linux check time rust session m1: \d+s, exit 0/);
});

test('a failed comparison still runs both sides, later hosts and capture pairs', () => {
  const result = run(compareStub, { STUB_FAIL_HOST: 'm1' });
  assert.equal(result.status, 1);
  assert.match(result.stdout, /case: selected failure/);
  assert.match(result.events, /end rust m1 9/);
  assert.match(result.events, /end ts k20 9/);
  assert.equal(result.events.trim().split('\n').at(-1), 'pair');
});
