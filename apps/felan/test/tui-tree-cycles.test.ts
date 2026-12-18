import { readFile } from 'node:fs/promises';
import { Worker } from 'node:worker_threads';
import ts from 'typescript';
import { expect, it } from 'vitest';

it('renders and navigates cyclic parents even when the cycle is filtered out', async () => {
  const source = await readFile(new URL('../src/tui/tree-navigator.ts', import.meta.url), 'utf8');
  const compiled = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText
    .replace(/from '([^']+)'/gu, (_match, specifier: string) => {
      const url = specifier.startsWith('.') ? new URL(`../dist/tui/${specifier}`, import.meta.url).href : import.meta.resolve(specifier);
      return `from '${url}'`;
    });
  const worker = new Worker(String.raw`
    const { parentPort, workerData } = require('node:worker_threads');
    (async () => {
      const { TreeNavigator } = await import('data:text/javascript;base64,' + Buffer.from(workerData).toString('base64'));
      const results = [];
      for (const hidden of [false, true]) {
        const tree = { revision: 1, branch: 'a', entries: [
          { id: 'a', parent: 'b', kind: hidden ? 'model_change' : 'message', role: 'user', summary: 'Cycle A', timestamp: 1 },
          { id: 'b', parent: 'a', kind: hidden ? 'model_change' : 'message', role: 'user', summary: 'Cycle B', timestamp: 2 },
          { id: 'child', parent: 'b', kind: 'message', role: 'user', summary: 'Visible child', timestamp: 3 },
        ] };
        let selected;
        const navigator = new TreeNavigator(tree, choice => { selected = choice?.entryId; });
        const initial = navigator.render(100).join('\n');
        for (const key of ['\x1b[A', '\x1b[B', '\x1b[1;3D', '\x1b[1;3C', 'z', '\x1b', '\r']) navigator.handleInput(key);
        results.push({ initial, selected });
      }
      parentPort.postMessage(results);
    })().catch(error => { throw error; });
  `, { eval: true, workerData: compiled });
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const results = await new Promise<Array<{ initial: string; selected: string }>>((resolve, reject) => {
      timer = setTimeout(() => reject(new Error('Cyclic tree navigation did not finish within 10 seconds.')), 10_000);
      worker.once('message', resolve); worker.once('error', reject);
    });
    expect(results[0]!.initial).toContain('Cycle A'); expect(results[0]!.initial).toContain('Cycle B');
    for (const result of results) {
      expect(result.initial).toContain('Visible child');
      expect(['a', 'b', 'child']).toContain(result.selected);
    }
  } finally { clearTimeout(timer); await worker.terminate(); }
}, 20_000);
