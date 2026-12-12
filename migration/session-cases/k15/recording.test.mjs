import assert from 'node:assert/strict';
import { test } from 'node:test';
import { codemodeDocsLine, portableCodemodeDocs, rustCodemodeDocs } from './recording.mjs';

const provider = 'provider-requests.jsonl';
const tsDocs = '/fixture/checkout with "quotes"/node_modules/pi-coding-agent/docs/codemode.md';
const placeholder = '<codemode-docs>';

function capture(path, { tool = 'codemode', newline = '\n', space } = {}) {
  const description = `Script reference${codemodeDocsLine(path).replace('\n', newline)}`;
  const body = JSON.stringify({
    messages: [{ role: 'user', content: codemodeDocsLine(tsDocs) }],
    tools: [
      { type: 'function', function: { name: tool, description, parameters: {} } },
      { type: 'function', function: { name: 'read', description: codemodeDocsLine(tsDocs), parameters: {} } },
    ],
  }, null, space);
  return {
    [provider]: JSON.stringify({ method: 'POST', path: '/v1/chat/completions', body }) + '\n',
    'transcripts/1.jsonl': JSON.stringify({ content: codemodeDocsLine(tsDocs) }) + '\n',
  };
}

test('only the exact documentation pointer in the codemode tool description changes', () => {
  const expected = capture(placeholder);
  assert.deepEqual(portableCodemodeDocs(capture(tsDocs), tsDocs), expected);
  assert.deepEqual(portableCodemodeDocs(capture(rustCodemodeDocs), rustCodemodeDocs), expected);
});

test('different paths, neighboring text and noncanonical provider bytes stay visible', () => {
  for (const files of [
    capture('/another/pi-coding-agent/docs/codemode.md'),
    capture(rustCodemodeDocs),
    capture(tsDocs, { tool: 'another-tool' }),
    capture(tsDocs, { space: 2 }),
  ]) assert.deepEqual(portableCodemodeDocs(files, tsDocs), files);
  assert.deepEqual(portableCodemodeDocs(capture(tsDocs, { newline: '\n\n' }), tsDocs),
    capture(placeholder, { newline: '\n\n' }));
});

test('only codemode descriptions in the catalog and stored tool declarations change', () => {
  const lines = rows => rows.map(row => JSON.stringify(row) + '\n').join('');
  function declarations(path) {
    const tools = [
      { name: 'codemode', description: codemodeDocsLine(path) },
      { name: 'read', description: codemodeDocsLine(tsDocs) },
    ];
    return {
      'server-frames.jsonl': lines([
        { connection: 'a', frame: { result: { snapshot: { catalog: { tools } } } } },
        { connection: 'a', frame: { change: { type: 'catalog.updated', catalog: { tools } } } },
        { connection: 'a', frame: { change: { type: 'tool.updated', tool: { name: 'codemode', output: codemodeDocsLine(tsDocs) } } } },
      ]),
      'transcripts/3.jsonl': lines([
        { type: 'message', message: { role: 'system', toolsAdded: tools } },
        { type: 'message', message: { role: 'user', content: codemodeDocsLine(tsDocs) } },
      ]),
    };
  }
  assert.deepEqual(portableCodemodeDocs(declarations(tsDocs), tsDocs), declarations(placeholder));
  assert.deepEqual(portableCodemodeDocs(declarations(rustCodemodeDocs), rustCodemodeDocs), declarations(placeholder));
});
