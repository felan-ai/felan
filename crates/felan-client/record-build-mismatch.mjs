import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { daemonMatchesInstalledBuild } from '../../original/apps/felan/dist/client/build-mismatch.js';

assert.equal(process.versions.node.split('.')[0], '22');
const composition = {
  managerPackage: '@felan-ai/felan', managerVersion: '0.5.0',
  providerDigest: 'a'.repeat(64), configDigest: 'b'.repeat(64),
};
const installed = { daemonVersion: '0.10.1', composition };
const mismatch = { daemonVersion: '0.10.1', expectedDaemonVersion: '0.10.0', composition };
const records = [];
const record = (name, mismatch, installed) => records.push({ name, mismatch, installed,
  expected: daemonMatchesInstalledBuild(mismatch, installed) });
record('exact installed build', mismatch, installed);
record('different daemon version', { ...mismatch, daemonVersion: '0.10.0' }, installed);
for (const [field, value] of Object.entries({ managerPackage: '@other/felan', managerVersion: '0.4.9',
  providerDigest: 'c'.repeat(64), configDigest: 'd'.repeat(64) })) {
  record(`different ${field}`, { ...mismatch, composition: { ...composition, [field]: value } }, installed);
}
const { composition: omitted, ...missing } = mismatch;
record('missing running composition', missing, installed);
record('active daemon work is allowed', { ...mismatch, activeWork: 12 }, installed);
record('loaded expectation does not affect the decision', { ...mismatch, expectedDaemonVersion: 'unrelated' }, installed);
writeFileSync(new URL('./cases/build-mismatch.json', import.meta.url), `${JSON.stringify(records, null, 2)}\n`, { flag: 'wx' });
console.log(`Recorded ${records.length} installed-build decisions.`);
