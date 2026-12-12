import assert from 'node:assert/strict';
import { readFileSync, realpathSync } from 'node:fs';
import { findPackageJSON } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { FELAN_VERSION } from '../../../apps/felan/dist/version.js';
import { loadHostConfig, resolveHostComposition } from '../../../apps/daemon/dist/daemon/host-config.js';
import rules from '../../session-cases/normalization.json' with { type: 'json' };

const checkout = new URL('../../../', import.meta.url).href;
const anchor = new URL('../../../apps/felan/dist/daemon-host.js', import.meta.url);
const legacyCheckout = pathToFileURL(`${rules.legacyCheckout}/`).href;
const modules = new Map();
function providerUrl(specifier) {
  if (!modules.has(specifier)) {
    const [, name, subpath] = /^(@felan-ai\/[^/]+)\/(.+)$/.exec(specifier) ?? [];
    assert(name, `Unknown fixture provider: ${specifier}`);
    const manifest = findPackageJSON(name, anchor);
    const target = JSON.parse(readFileSync(manifest, 'utf8')).exports[`./${subpath}`]?.import;
    assert(target?.startsWith('./'), `Expected a direct ESM export for ${specifier}`);
    const url = pathToFileURL(realpathSync(resolve(dirname(manifest), target))).href;
    assert(url.startsWith(checkout), `Provider resolves outside the worktree: ${specifier}`);
    modules.set(specifier, url.slice(checkout.length));
  }
  return modules.get(specifier);
}

export async function fixtureMetadata(i, startupFailure) {
  const path = resolve(fileURLToPath(checkout));
  // The comparator assumes the legacy checkout, so a reference recorded there does not repeat the recorder's home directory.
  const fixture = { root: i.root, uid: process.getuid(), platform: process.platform, ...(path !== rules.legacyCheckout && { checkout: path }) };
  if (i.providerPort !== undefined) fixture.providerPort = i.providerPort;
  if (startupFailure) return fixture;
  const config = await loadHostConfig({ agentDir: i.agent, explicitPath: i.host });
  async function digests(base) {
    const { providerDigest, configDigest } = await resolveHostComposition(config, {
      packageName: '@felan-ai/felan', version: FELAN_VERSION, resolveFrom: anchor.href,
      resolveProvider: name => base + providerUrl(name),
    });
    return { providerDigest, configDigest };
  }
  fixture.composition = await digests(checkout);
  fixture.portableComposition = await digests('file:///fixture-checkout/');
  fixture.legacyComposition = await digests(legacyCheckout);
  return fixture;
}

export function legacyFixtureMetadata(fixture) {
  return { ...rules.legacyFixture, composition: fixture.legacyComposition, portableComposition: fixture.portableComposition };
}
