import { json, state, store } from './fixture.mjs';
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
const s = store();
try {
  const actual = state(s);
  assert.deepEqual(JSON.parse(json(actual)), JSON.parse(readFileSync(0, 'utf8')));
  console.log(json(actual));
} finally {
  s.close();
}
