import assert from 'node:assert/strict';
import test from 'node:test';
import { reachableProviderStatus } from './provider-status.mjs';

const processing = { session: '$root', change: 'presentation.updated', presentation: 'memory', text: 'Memory: processing · 5 pending' };
const removed = { session: '$root', change: 'presentation.removed' };

test('reachable memory accepts exactly one optional duplicate processing notification', () => {
  const expected = [processing, removed];
  assert.deepEqual(reachableProviderStatus(expected), expected);
  assert.deepEqual(reachableProviderStatus([processing, processing, removed]), expected);
  for (const notifications of [
    [], [removed], [processing], [processing, processing, processing, removed],
    [processing, removed, processing],
    [processing, { ...processing, text: 'Memory: processing · 4 pending' }, removed],
    [processing, { ...processing, session: '$other' }, removed],
    [processing, { ...processing, presentation: 'other' }, removed],
    [processing, { ...processing, extra: true }, removed],
    [processing, processing, { ...removed, session: '$other' }],
  ]) {
    assert.deepEqual(reachableProviderStatus(notifications), notifications);
    assert.notDeepEqual(reachableProviderStatus(notifications), expected);
  }
});
