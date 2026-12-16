#!/usr/bin/env node
// Makes `original/`, the built TypeScript original at the commit named in migration/ORIGINAL, or checks that it is there.
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
export const original = join(repo, 'original');
// Inside node_modules, which the original's own .gitignore covers, so the checkout stays clean.
const stamp = join(original, 'node_modules', '.felan-original');
const built = ['apps/felan/dist/daemon-host.js', 'apps/felan/dist/cli.js', 'apps/daemon/dist/client.js'];

export function pin() {
  const value = readFileSync(join(repo, 'migration/ORIGINAL'), 'utf8').trim();
  if (!/^[0-9a-f]{40}$/.test(value)) throw new Error('migration/ORIGINAL must hold one full commit hash');
  return value;
}

function git(args, cwd = repo) {
  const result = spawnSync('/usr/bin/git', args, { cwd, encoding: 'utf8' });
  return { ok: result.status === 0, out: (result.stdout ?? '').trim(), err: (result.stderr ?? '').trim() };
}

// Returns undefined when `original/` is the built original at the pin, otherwise one sentence that says what is wrong.
export function problem() {
  const want = pin();
  if (!existsSync(join(original, '.git'))) return `original/ is missing`;
  const head = git(['rev-parse', 'HEAD'], original);
  if (!head.ok) return `original/ is not a git checkout: ${head.err}`;
  if (head.out !== want) return `original/ is at ${head.out.slice(0, 8)}, and migration/ORIGINAL names ${want.slice(0, 8)}`;
  const changed = git(['status', '--porcelain', '--untracked-files=no'], original);
  if (!changed.ok || changed.out) return `original/ has changed files: ${(changed.out || changed.err).split('\n')[0]}`;
  if (!existsSync(stamp) || readFileSync(stamp, 'utf8').trim() !== want) return `original/ was not built at ${want.slice(0, 8)}`;
  const missing = built.find(path => !existsSync(join(original, path)));
  if (missing) return `original/${missing} is missing`;
}

export function assertOriginal() {
  const found = problem();
  if (found) throw new Error(`${found}. Run: node migration/tools/original/setup.mjs`);
}

function run(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, stdio: 'inherit' });
  if (result.status !== 0) throw new Error(`${command} ${args.join(' ')} failed with ${result.status ?? result.signal}`);
}

function setup() {
  const want = pin();
  if (!git(['cat-file', '-e', `${want}^{commit}`]).ok) {
    throw new Error(`Commit ${want} is not in this repository. Fetch the branch main first.`);
  }
  if (!existsSync(join(original, '.git'))) {
    run('/usr/bin/git', ['worktree', 'add', '--detach', original, want], repo);
  } else if (git(['rev-parse', 'HEAD'], original).out !== want) {
    const changed = git(['status', '--porcelain'], original);
    if (!changed.ok || changed.out) throw new Error(`original/ has changes, so it is not moved: ${(changed.out || changed.err).split('\n')[0]}`);
    run('/usr/bin/git', ['checkout', '--detach', want], original);
    // The packages and the build of the commit before must not stay: a package that the new commit no longer uses
    // would still be found by a tool that looks through the package store.
    run('/usr/bin/git', ['clean', '-fdX', '-q'], original);
  }
  // The package store usually has every package already. `--prefer-offline` reaches the registry only for one it lacks.
  run('pnpm', ['install', '--frozen-lockfile', '--prefer-offline'], original);
  run('pnpm', ['build'], original);
  writeFileSync(stamp, `${want}\n`);
  const found = problem();
  if (found) throw new Error(found);
  console.log(`original/ is built at ${want}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const mode = process.argv[2] ?? 'setup';
    if (mode === 'check') {
      const found = problem();
      if (found) throw new Error(`${found}. Run: node migration/tools/original/setup.mjs`);
      console.log(`original/ is built at ${pin()}`);
    } else if (mode === 'setup') {
      setup();
    } else {
      throw new Error('Usage: node migration/tools/original/setup.mjs [setup|check]');
    }
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
