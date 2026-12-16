import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import vm from 'node:vm';

const mode = process.argv[2];
assert(['record', 'compare'].includes(mode), 'Use record or compare.');
const source = readFileSync(new URL('../../../original/apps/daemon/dist/daemon/tree.js', import.meta.url), 'utf8');
const start = source.indexOf('function formatToolCall(');
assert(start >= 0);
const format = vm.runInNewContext(`${source.slice(start).replace(/\/\/# sourceMappingURL=.*$/u, '')}\nformatToolCall`, {
  homedir: () => '/home/fixture',
});
const values = [['absent', undefined], ['null', null], ['zero', 0], ['positive', 126],
  ['negative', -3], ['fraction', 1.5], ['digits', '12'], ['empty', '']];
const inputs = [];
for (const key of ['path', 'file_path']) {
  for (const [offsetName, offset] of values) {
    for (const [limitName, limit] of values) {
      inputs.push({ id: `read-${key}-${offsetName}-${limitName}`, name: 'read',
        args: { [key]: '/home/fixture/README.md', ...(offset === undefined ? {} : { offset }),
          ...(limit === undefined ? {} : { limit }) } });
    }
  }
}
for (const name of ['read', 'write', 'edit', 'bash', 'grep', 'find', 'ls', 'custom']) {
  for (const [id, args] of Object.entries({ absent: {}, null: null, number: 42, string: 'value',
    paths: { path: '/home/fixture/file', file_path: 'fallback', command: ' \tprintf hello\n ', pattern: '*.rs' },
    fallback: { path: '', file_path: 'fallback', pattern: '' },
    values: { path: 12, command: 42, pattern: ['a', null, 'b'] },
    long: { command: ` \t${'x'.repeat(60)}\n`, pattern: 'a'.repeat(60) },
    unicode: { command: 'café 😀\n\tvalue', path: '/home/fixture/日本語.md' },
    prefix: { path: '/home/fixture-extra/file' } })) {
    inputs.push({ id: `${name}-${id}`, name, args });
  }
}
const capture = () => inputs.map(({ id, name, args }) => ({ id,
  call: { name, arguments: args }, title: format(name, args) }));
const actual = capture();
assert.deepEqual(capture(), actual);
const file = new URL('../../../crates/felan-daemon/tests/fixtures/tool-titles.json', import.meta.url);
if (mode === 'record') writeFileSync(file, JSON.stringify(actual, null, 2) + '\n');
else assert.deepEqual(actual, JSON.parse(readFileSync(file, 'utf8')));
console.log(`${actual.length} tool titles ${mode === 'record' ? 'recorded and reproduced' : 'matched'} on the original`);
