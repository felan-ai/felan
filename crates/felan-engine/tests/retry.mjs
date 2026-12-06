import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';

const utils = new URL('../../../packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/', import.meta.url);
const { isContextOverflow } = await import(new URL('overflow.js', utils));
const { isRetryableAssistantError } = await import(new URL('retry.js', utils));
const errors = [
  'Throttling error: reduce concurrent requests',
  'Provider reported Throttling error: reduce concurrent requests',
  'upstream SSE stream failed',
  'upstream_sse_stream_failed',
  'Provider stopped with: MALFORMED_RESPONSE',
  'decoded body exceeds 50331648 bytes',
  'upstream SSE stream failed: decoded body exceeds 500 bytes',
  'Throttling error: decoded body exceeds 50331648 bytes',
  'decoded body exceeds request bytes',
];
const cases = errors.map(errorMessage => {
  const message = { stopReason: 'error', errorMessage };
  const overflow = isContextOverflow(message);
  return { message, retry: !overflow && isRetryableAssistantError(message) };
});
const url = new URL('./retry.json', import.meta.url);
const output = JSON.stringify(cases, null, 2) + '\n';
if (process.argv.includes('--write')) await writeFile(url, output);
else assert.equal(await readFile(url, 'utf8'), output);
console.log(`${cases.length} provider errors`);
