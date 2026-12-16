import assert from 'node:assert/strict';
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = fileURLToPath(new URL('../../../original/', import.meta.url));
const files = (path, seen) => {
  const stat = lstatSync(path);
  if (stat.isSymbolicLink()) return 0;
  if (stat.isDirectory()) {
    return readdirSync(path).filter((name) => name !== 'node_modules').reduce((n, name) => n + files(join(path, name), seen), 0);
  }
  if (!stat.isFile() || seen.has(path)) return 0;
  seen.add(path);
  return stat.size;
};

export function installSize(binary) {
  const packages = new Set(), seenFiles = new Set();
  const app = join(repo, 'apps/felan/package.json'), appRequire = createRequire(app);
  function visit(path) {
    if (packages.has(path)) return 0;
    const manifest = JSON.parse(readFileSync(path, 'utf8'));
    packages.add(path);
    const directory = dirname(path), require = createRequire(path);
    const rel = relative(repo, directory);
    assert(!rel.startsWith('..'), `Dependency ${manifest.name} resolves outside the checkout`);
    const workspace = /^(?:apps|packages)\/[^/]+$/.test(rel);
    let size = workspace
      ? [...new Set(['package.json', ...manifest.files])].reduce((sum, name) => {
        assert(!name.includes('..') && !name.startsWith('/') && !/[*!?]/.test(name), `Unsupported package files entry ${name}`);
        const path = join(directory, name);
        return sum + (existsSync(path) ? files(path, seenFiles) : 0);
      }, 0)
      : files(directory, seenFiles);
    const dependencies = { ...manifest.peerDependencies, ...manifest.dependencies, ...manifest.optionalDependencies };
    for (const name of Object.keys(dependencies)) {
      const folders = [
        ...(require.resolve.paths(name) ?? []),
        ...(manifest.peerDependencies?.[name] ? appRequire.resolve.paths(name) ?? [] : []),
      ];
      const match = folders.map((folder) => join(folder, name, 'package.json')).find(existsSync);
      if (match) size += visit(realpathSync(match));
      else {assert(
          manifest.optionalDependencies?.[name] || manifest.peerDependenciesMeta?.[name]?.optional,
          `Missing production dependency ${name} of ${manifest.name}`,
        );}
    }
    return size;
  }
  const packageBytes = visit(app);
  return { nodeBytes: statSync(process.execPath).size, packageBytes, packageCount: packages.size, rustBytes: statSync(binary).size };
}
