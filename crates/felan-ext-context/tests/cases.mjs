const user = (content, timestamp) => ({ role: 'user', content, timestamp });
const assistant = (content, timestamp) => ({ role: 'assistant', content, timestamp });
const phase = {
  role: 'custom', customType: 'pi-prewalk:planning', content: 'Planning guidance',
  display: false, timestamp: 2,
};
const stale = {
  role: 'custom', customType: 'pi-progressive-context', content: 'Previous instructions',
  display: false, timestamp: 19,
};
const read = (path, toolName = 'read', isError = false) => ({ op: 'read', path, toolName, isError });
const context = (...messages) => ({ op: 'context', messages });
const input = (text) => ({ op: 'input', text });
const command = (hasUI = true) => ({ op: 'command', hasUI });

const original = user('Task');
const task = user('Task', 1);
const turn = assistant('Read files', 3);
const deeper = assistant('Read deeper file', 4);
const next = assistant('Continue', 5);
const summary = user('Compaction summary', '2026-01-01T00:00:00.000Z');

export const cases = [
  {
    name: 'session_and_command',
    files: { 'nested/AGENTS.md': 'Nested instructions', 'nested/file.ts': 'export {};' },
    steps: [
      context(original), command(), command(false), read('nested/file.ts'),
      context(original), context(original, stale, next), command(), command(false),
      { op: 'start' }, context(original, stale),
      read('nested/file.ts'), context(original), context(), context(original),
    ],
  },
  {
    name: 'stable_anchor_and_compaction',
    files: {
      'nested/AGENTS.md': 'Nested instructions', 'nested/file.ts': 'export {};',
      'nested/deeper/AGENTS.md': 'Deeper instructions', 'nested/deeper/file.ts': 'export {};',
    },
    steps: [
      read('nested/file.ts'), context(task, phase), context(task, phase, turn),
      read('nested/file.ts'), context(task, phase, turn),
      read('nested/deeper/file.ts'), context(task, phase, turn, deeper),
      context(task, phase, turn, stale, deeper, next),
      { op: 'compact' }, context(summary), context(summary, next),
      context(user('Similar message', 1), summary, next),
    ],
  },
  {
    name: 'nested_order_and_bytes',
    files: {
      'AGENTS.md': 'Root instructions', 'root.ts': '',
      'one/AGENTS.md': '\ufeffOuter instructions\n\t \ufeff', 'one/CLAUDE.md': 'Must not load',
      'one/two/CLAUDE.md': [0x66, 0x6f, 0x80], 'one/two/file.ts': '',
    },
    steps: [
      read('root.ts'), read('one/two/file.ts', 'read', true), read('one/two/file.ts', 'write'),
      read(7), read(null), read(''), read('@'), context(),
      read('one/./two/../two/file.ts'), read('$CWD/one/two/file.ts'),
      context(task), command(),
    ],
  },
  {
    name: 'cli_blocks',
    files: {
      'xml/AGENTS.md': 'Entity instructions', 'xml/a&b.ts': '',
      'quotes/AGENTS.md': 'Quotes and brackets', 'quotes/\'"<>.ts': '',
      'nested-entity/AGENTS.md': 'One level of decoding', 'nested-entity/&lt;.ts': '',
      'number/AGENTS.md': 'Numeric entities stay literal', 'number/&#38;.ts': '',
      'ignore/AGENTS.md': 'Should not load', 'ignore/file.ts': '',
      'last/AGENTS.md': 'Last name attribute wins', 'last/file.ts': '',
    },
    steps: [
      input('<filE source="cli" nAME=" @xml/a&amp;b.ts ">decoded</file> <file name="@xml/a&b.ts">duplicate</file>'),
      input('<file\ufeffname=\'quotes/&apos;&quot;&lt;&gt;.ts\'>quoted</file> <file name="nested-entity/&amp;lt;.ts">nested</file>'),
      input('<file name="number/&#38;.ts">number</file> <file name="ignore/file.ts" name="last/file.ts">last</file>'),
      input('<file name ="ignore/file.ts"> <file filename="ignore/file.ts"> <file name="ignore/\nfile.ts"> <file\u0085name="ignore/file.ts">'),
      context(task),
    ],
  },
  {
    name: 'containment',
    files: {
      '$ROOT/outside/file.ts': '', '$ROOT/outside/AGENTS.md': 'Must not escape',
      'scope/AGENTS.md': 'Must not load on escape', 'allow/file.ts': '',
      'allow/CLAUDE.md': 'Fallback after symlink denied',
    },
    links: {
      'scope/escape': '$ROOT/outside', 'allow/AGENTS.md': '$ROOT/outside/AGENTS.md',
    },
    steps: [
      input('<file name="../outside/file.ts">outside</file>'), read('$ROOT/outside/file.ts'),
      read('$CWD-other/file.ts'), context(),
      input('<file name="scope/escape/file.ts">outside</file>'),
      read('scope/escape/file.ts'), context(),
      read('allow/file.ts'), context(task),
    ],
  },
  {
    name: 'failures_and_retries',
    files: { 'nested/first.ts': '', 'nested/second.ts': '', 'later/AGENTS.md': 'Observed file first' },
    steps: [
      read('nested/first.ts'), { op: 'write', path: 'nested/AGENTS.md', content: 'Too late' },
      read('nested/second.ts'), input('<file name="later/file.ts">missing</file>'), context(),
      { op: 'write', path: 'later/file.ts', content: '' }, read('later/file.ts'), context(task),
    ],
  },
];
