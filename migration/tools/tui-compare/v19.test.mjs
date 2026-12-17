import assert from 'node:assert/strict';
import { test } from 'node:test';
import { hasInstalledImage, names, patchProviderIdentity } from './scenarios/v19.mjs';

test('old client patch changes only same-length packaged provider identities', () => {
  const identity = 'felan-daemon-bin/platform/v1';
  const bytes = Buffer.from(`header\0${identity}\0middle\0${identity}\0tail`);
  const size = bytes.length;
  assert.equal(patchProviderIdentity(bytes), 2);
  assert.equal(bytes.length, size);
  assert.equal(bytes.toString(), `header\0${identity.replace('v1', 'v0')}\0middle\0${identity.replace('v1', 'v0')}\0tail`);
  assert.throws(() => patchProviderIdentity(bytes), /No packaged provider identity found/u);
});

test('old client patch refuses a version-only executable', () => {
  const bytes = Buffer.from('0.8.14\0@felan-ai/daemon\x000.8.14');
  const before = Buffer.from(bytes);
  assert.throws(() => patchProviderIdentity(bytes), /Supply --client-old/u);
  assert.deepEqual(bytes, before);
});

test('the complete stale-client run includes user exit during a deferred retry', () => {
  assert.equal(names.length, 4);
  assert(names.includes('exit-while-waiting'));
});

test('mapped executable check pairs path and inode within one lsof file record', () => {
  const listing = 'p123\nftxt\ni456\nn/tmp/client\nftxt\ni789\nn/tmp/helper\n';
  assert(hasInstalledImage(listing, '/tmp/client', 456));
  assert(hasInstalledImage(listing, '/tmp/helper', 789));
  assert(!hasInstalledImage(listing, '/tmp/client', 789));
  assert(!hasInstalledImage(listing, '/tmp/other', 456));
});
