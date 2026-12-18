import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { isBuiltin, registerHooks } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const felanRoot = new URL('../../', import.meta.url);
const workspaceRoot = new URL('../../', felanRoot);
const hostPath = new URL('src/host.json', felanRoot);
const config = readJson(hostPath);
const loaded = new Set();
const hook = registerHooks({
  load(url, context, nextLoad) {
    if (!isBuiltin(url)) loaded.add(url);
    return nextLoad(url, context);
  },
});

const bootstrap = import.meta.resolve('@felan-ai/daemon/daemon-bootstrap');
const { resolveHostComposition } = await import(bootstrap);
await import(new URL('./service.js', bootstrap).href);
const composition = await resolveHostComposition({
  config, source: { kind: 'packaged-default', path: fileURLToPath(hostPath) }, digest: '',
}, {
  packageName: '@felan-ai/felan',
  version: readJson(new URL('package.json', felanRoot)).version,
  resolveFrom: new URL('dist/daemon-host.js', felanRoot).href,
  resolveProvider: specifier => import.meta.resolve(specifier),
});
for (const url of new Set(composition.providers.map(provider => provider.moduleUrl))) await import(url);
const { importLocalExtension } = await import(new URL('dist/providers/extensions.js', felanRoot).href);
for (const extension of config.extensions) await importLocalExtension(extension.package);
hook.deregister();

const manifests = new Map();
const packages = new Map();
const typeboxNames = ['typebox', '@sinclair/typebox'];
const typeboxVersions = new Set();
let insightsReportLoaded = false;
for (const url of loaded) {
  const manifest = new URL(url).protocol === 'file:' ? moduleManifest(url) : { name: new URL(url).protocol };
  packages.set(manifest.name, (packages.get(manifest.name) ?? 0) + 1);
  if (typeboxNames.includes(manifest.name)) typeboxVersions.add(`${manifest.name}@${manifest.version}`);
  if (manifest.name === '@felan-ai/ext-insights' && new URL(url).pathname.endsWith('/generated/report-app.js')) {
    insightsReportLoaded = true;
  }
}

const workspaceManifests = [readJson(new URL('package.json', workspaceRoot))];
for (const group of ['apps', 'packages']) {
  const directory = fileURLToPath(new URL(`${group}/`, workspaceRoot));
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name, 'package.json');
    if (entry.isDirectory() && existsSync(path)) workspaceManifests.push(readJson(path));
  }
}
const piManifest = moduleManifest(import.meta.resolve('@earendil-works/pi-coding-agent'));
const expectedTypeboxVersions = new Set();
for (const manifest of [...workspaceManifests, piManifest]) {
  for (const field of ['dependencies', 'devDependencies', 'optionalDependencies']) {
    for (const name of typeboxNames) {
      const version = manifest[field]?.[name];
      if (version === undefined) continue;
      assert.match(version, /^\d+\.\d+\.\d+(?:-[\w.-]+)?(?:\+[\w.-]+)?$/u, `${manifest.name} must pin ${name} to an exact version`);
      expectedTypeboxVersions.add(`${name}@${version}`);
    }
  }
}

console.log(JSON.stringify({
  moduleCount: loaded.size,
  packages: [...packages].map(([name, modules]) => ({ name, modules }))
    .sort((a, b) => b.modules - a.modules || a.name.localeCompare(b.name)),
  typeboxVersions: [...typeboxVersions].sort(),
  expectedTypeboxVersions: [...expectedTypeboxVersions].sort(),
  insightsReportLoaded,
}));

function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function moduleManifest(url) {
  return directoryManifest(dirname(fileURLToPath(url)));
}

function directoryManifest(directory) {
  if (manifests.has(directory)) return manifests.get(directory);
  const path = join(directory, 'package.json');
  let manifest = existsSync(path) ? readJson(path) : undefined;
  if (!manifest?.name) {
    const parent = dirname(directory);
    assert.notEqual(parent, directory, `Cannot identify the package for ${directory}`);
    manifest = directoryManifest(parent);
  }
  manifests.set(directory, manifest);
  return manifest;
}
