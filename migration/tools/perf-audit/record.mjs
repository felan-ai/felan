import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';

if (process.versions.node.split('.')[0] !== '22') {
  throw new Error('Record with Node.js 22.');
}

const { encodeFrame } = await import('../../../original/packages/session-protocol/dist/framing.js');
const text = (tokens) => ' word'.repeat(tokens - 2) + ' "é🙂"\n';
const assistant = (tokens) => ({
  role: 'assistant',
  content: [{ type: 'text', text: text(tokens) }],
  api: 'openai-completions',
  provider: 'openai',
  model: 'gpt-test',
  usage: {
    input: 50, output: tokens, cacheRead: 0, cacheWrite: 0, totalTokens: 50 + tokens,
    cost: { input: 0.0000001, output: 0.01, cacheRead: 0, cacheWrite: 0, total: 0.0100001 },
  },
  stopReason: 'pending',
  timestamp: 1700000000000,
});
const history = (turns) => Array.from({ length: turns }, (_, i) => [
  { role: 'user', content: `${i}:` + text(50), timestamp: 1700000000000 + 2 * i },
  { ...assistant(400), timestamp: 1700000000001 + 2 * i },
]).flat();
const inputs = [
  ...[50, 2000, 20000].map((n) => [`${n}-token`, { v: 1, message: assistant(n) }]),
  ['500-turn', { v: 1, messages: history(500) }],
  ['json-edges', { named: '\u0001\u2028', '10': 1e21, '2': 1e-7, '01': -0 }],
];
const cases = inputs.map(([name, value]) => {
  const frame = encodeFrame(value);
  return { name, bytes: frame.length, sha256: createHash('sha256').update(frame).digest('hex') };
});
writeFileSync(new URL('./cases.json', import.meta.url), JSON.stringify({ node: process.version, cases }, null, 2) + '\n');
