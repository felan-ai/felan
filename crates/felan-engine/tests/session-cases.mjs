import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';

const root = new URL('../../../migration/session-cases/', import.meta.url);
const cases = [
  ['scenarios-native-compaction', 'compact-byte-limit', ['reference']],
  ['scenarios-native-compaction', 'retry-malformed-response', ['reference']],
  ['scenarios-native-compaction', 'retry-upstream-sse', ['reference']],
  ['scenarios-k7', 'retry-throttling', ['reference-k7']],
  ['scenarios', 'session-tree-destination', ['reference', 'reference-k4']],
];
const lines = path => readFileSync(new URL(path, root), 'utf8').trim().split('\n').map(line => JSON.parse(line));
const summary = body => JSON.parse(body).messages[0].content.startsWith('You are a context summarization assistant.');
for (const [catalog, name, references] of cases) {
  assert(existsSync(new URL(`${catalog}/${name}.json`, root)), `Missing scenario: ${catalog}/${name}`);
  for (const reference of references) {
    const path = `${reference}/${name}`;
    const requests = lines(`${path}/provider-requests.jsonl`).map(request => request.body);
    if (name === 'compact-byte-limit') {
      assert.deepEqual(requests.map(summary), [false, false, false, true, true, false]);
      assert(lines(`${path}/server-frames.jsonl`).some(({ frame }) => frame.change?.presentation?.id === 'compaction:progress'));
    } else if (name === 'session-tree-destination') {
      assert.deepEqual(requests.map(summary), [true]);
      assert.match(requests[0], /The abandoned user prompt mentions a violet bicycle/);
      assert.doesNotMatch(requests[0], /The custom leaf mentions a red bridge/);
    } else {
      assert.equal(requests.length, 2);
      assert.equal(requests[0], requests[1]);
    }
    console.log(`${path} checked`);
  }
}
