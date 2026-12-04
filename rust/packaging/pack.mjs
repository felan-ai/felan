#!/usr/bin/env node
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, copyFileSync, cpSync, mkdirSync, statSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const [version, output, target, binary, ...extra] = process.argv.slice(2);
const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '../..');
const targets = JSON.parse(readFileSync(join(here, 'targets.json'), 'utf8'));
assert(extra.length === 0 && version && output && (target === 'main' ? !binary : Object.hasOwn(targets, target) && binary),
  'Usage: pack.mjs <version> <directory-under-/tmp> main | pack.mjs <version> <directory-under-/tmp> <target> <binary>');
const numeric = '(?:0|[1-9]\\d*)';
const label = `(?:${numeric}|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)`;
assert.match(version, new RegExp(`^${numeric}\\.${numeric}\\.${numeric}(?:-${label}(?:\\.${label})*)?$`));
const out = realpathSync(output);
const inTmp = relative(realpathSync('/tmp'), out);
assert(inTmp && inTmp !== '..' && !inTmp.startsWith(`..${sep}`), 'Use a fresh output directory under /tmp.');
const work = mkdtempSync('/tmp/felan-pack.');
const name = '@felan-ai/felan-rust';
const platformName = ({ os, cpu }) => `${name}-${os}-${cpu}`;

try {
  const packageDir = join(work, 'package');
  mkdirSync(packageDir);
  const manifest = {
    name, version, license: 'MIT', description: 'Felan Code native command line',
    repository: { type: 'git', url: 'git+https://github.com/felan-ai/felan.git', directory: 'rust/packaging' },
    publishConfig: { access: 'public', provenance: true },
  };
  for (const file of ['LICENSE', 'NOTICE']) copyFileSync(join(repo, file), join(packageDir, file));
  if (target === 'main') {
    manifest.engines = { node: '>=22.23.4' };
    manifest.bin = { felan: 'launcher.cjs' };
    manifest.optionalDependencies = Object.fromEntries(Object.values(targets).map((item) => [platformName(item), version]));
    manifest.files = ['launcher.cjs', 'NOTICE'];
    copyFileSync(join(here, 'launcher.cjs'), join(packageDir, 'launcher.cjs'));
    chmodSync(join(packageDir, 'launcher.cjs'), 0o755);
  } else {
    const { os, cpu, libc } = targets[target];
    manifest.name = platformName(targets[target]);
    manifest.os = [os];
    manifest.cpu = [cpu];
    if (libc) manifest.libc = [libc];
    manifest.files = ['bin/felan', 'NOTICE', 'licenses/'];
    mkdirSync(join(packageDir, 'bin'));
    copyFileSync(binary, join(packageDir, 'bin/felan'));
    chmodSync(join(packageDir, 'bin/felan'), 0o755);
    const commit = readFileSync(join(dirname(binary), 'build.tsv'), 'utf8').trimEnd().split('\t');
    assert.match(commit[0], /^[a-f0-9]{40}$/);
    assert.equal(Number(commit[3]), statSync(binary).size, 'File size differs from build.tsv');
    assert.equal(commit[1], target, 'Binary target does not match package target');
    cpSync(join(dirname(binary), 'cargo-licenses'), join(packageDir, 'licenses/crates.io'), { recursive: true });
    const git = (...args) => execFileSync('git', ['-C', repo, ...args]);
    for (const file of git('ls-tree', '-r', '-z', '--name-only', commit[0], 'rust/crates').toString().split('\0')) {
      if (!/(LICENSE|NOTICE|COPYING)/i.test(basename(file))) continue;
      const dest = join(packageDir, 'licenses', relative('rust/crates', file));
      mkdirSync(dirname(dest), { recursive: true });
      writeFileSync(dest, git('show', `${commit[0]}:${file}`));
    }
  }
  writeFileSync(join(packageDir, 'package.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  const artifact = execFileSync('npm', [
    'pack', '--offline', '--ignore-scripts', '--json', '--userconfig', join(work, 'user.npmrc'),
    '--globalconfig', join(work, 'global.npmrc'),
    '--registry=http://127.0.0.1:9', '--cache', join(work, 'cache'), '--pack-destination', out,
  ], { cwd: packageDir, env: { PATH: process.env.PATH, HOME: work, TMPDIR: work }, encoding: 'utf8' });
  const [packed] = JSON.parse(artifact);
  const files = packed.files.map((file) => file.path);
  for (const file of ['package.json', 'LICENSE', 'NOTICE', target === 'main' ? 'launcher.cjs' : 'bin/felan']) {
    assert(files.includes(file), `npm omitted ${file}`);
  }
  console.log(join(out, packed.filename));
} finally {
  rmSync(work, { recursive: true, force: true });
}
