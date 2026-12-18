import { readFileSync, realpathSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { ROOT } from './lib.mjs';

// The checkout can have any directory name, so workspace files are recognized by the repository root, not by a path segment.
const roots = [...new Set([ROOT, realpathSync(ROOT)])].map(path => pathToFileURL(path).href.replace(/\/?$/u, '/'));

export function modulePackage(url) {
  if (url.startsWith('node:')) return 'node:builtin';
  const root = roots.find(prefix => url.startsWith(prefix));
  if (root) url = `<repo>/${url.slice(root.length)}`;
  const index = url.lastIndexOf('/node_modules/');
  if (index >= 0) {
    const parts = url.slice(index + '/node_modules/'.length).split('/');
    return parts[0].startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
  }
  const workspace = url.match(/^<repo>\/((?:apps|packages)\/[^/]+)\//u);
  return workspace ? `<repo>/${workspace[1]}` : url.startsWith('file:') ? 'other-file' : 'other';
}

export function groupCensus(modules, hello = Infinity) {
  const seen = new Set(); const groups = new Map(); const versions = new Set();
  let bytes = 0;
  for (const entry of modules) {
    if (entry.url.startsWith('node:') || entry.at > hello || seen.has(entry.url)) continue;
    seen.add(entry.url); bytes += entry.bytes;
    const name = modulePackage(entry.url);
    const group = groups.get(name) ?? { package: name, modules: 0, bytes: 0 };
    group.modules++; group.bytes += entry.bytes; groups.set(name, group);
    if (name === 'typebox' || name === '@sinclair/typebox') {
      let version = entry.version ?? entry.url.match(/\/\.pnpm\/(?:@sinclair\+)?typebox@([^/]+)\//u)?.[1]?.split('_')[0];
      if (!version && entry.url.startsWith('file:')) {
        try {
          const path = fileURLToPath(entry.url).split('/node_modules/').slice(0, -1).join('/node_modules/') + `/node_modules/${name}/package.json`;
          version = JSON.parse(readFileSync(path, 'utf8')).version;
        } catch { throw new Error(`Cannot identify the loaded TypeBox version for ${entry.url}`); }
      }
      if (!version) throw new Error(`Cannot identify the loaded TypeBox version for ${entry.url}`);
      versions.add(`${name}@${version}`);
    }
  }
  return { modules: seen.size, bytes, typeboxVersions: [...versions].sort(), packages: [...groups.values()].sort((a, b) => b.modules - a.modules || a.package.localeCompare(b.package)) };
}
