import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';

const utils = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/', import.meta.url);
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
  '429 rate limit: you reached your monthly shared allowance',
  "429 rate limit: you've reached today's shared limit",
  '429 rate limit exceeded. Monthly Google AI Ultra allowance reached',
  '429 rate limit: model is not available on the Google AI Ultra plan',
  '429 rate limit exceeded: too many requests per minute',
  "429 rate limit: reached today's\nshared limit",
  "429 rate limit: reached today's\u2028shared limit",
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
