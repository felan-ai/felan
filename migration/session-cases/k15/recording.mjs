import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { captureScenario } from '../../tools/session-compare/capture.mjs';
import { ownProcesses } from '../own-processes.mjs';
import { compareSlot } from '../../tools/compare-slot.mjs';
import { setTimeout as sleep } from 'node:timers/promises';

export const rustCodemodeDocs = 'https://cdn.jsdelivr.net/npm/@earendil-works/pi-coding-agent@1.10.0/docs/codemode.md';

export function tsCodemodeDocs() {
  const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/', import.meta.url);
  return join(realpathSync(pi), 'docs', 'codemode.md');
}

export const codemodeDocsLine = path => `\nWhen a script does not work as described: ${path}.`;

function rewriteLines(text, rewrite) {
  return text.split('\n').map(line => {
    if (!line) return line;
    const row = JSON.parse(line);
    return JSON.stringify(row) === line && rewrite(row) ? JSON.stringify(row) : line;
  }).join('\n');
}

export function portableCodemodeDocs(files, path) {
  const suffix = codemodeDocsLine(path);
  const replace = tool => {
    if (tool?.name !== 'codemode' || !tool.description?.endsWith(suffix)) return false;
    tool.description = tool.description.slice(0, -suffix.length) + codemodeDocsLine('<codemode-docs>');
    return true;
  };
  const out = { ...files };
  for (const [file, text] of Object.entries(files)) {
    if (file === 'provider-requests.jsonl') {
      out[file] = rewriteLines(text, row => {
        if (row.path !== '/v1/chat/completions') return false;
        const body = JSON.parse(row.body);
        if (JSON.stringify(body) !== row.body) return false;
        if (!body.tools?.some(tool => tool.type === 'function' && replace(tool.function))) return false;
        row.body = JSON.stringify(body);
        return true;
      });
    } else if (file === 'server-frames.jsonl') {
      out[file] = rewriteLines(text, ({ frame }) => {
        const catalog = frame?.result?.snapshot?.catalog
          ?? (frame?.change?.type === 'catalog.updated' ? frame.change.catalog : undefined);
        return catalog?.tools?.some(replace);
      });
    } else if (/^transcripts\/\d+\.jsonl$/.test(file)) {
      out[file] = rewriteLines(text, ({ type, message }) =>
        type === 'message' && message?.role === 'system' && message.toolsAdded?.some(replace));
    }
  }
  return out;
}

export async function captureOffline(scenario, binary, includeFixture = false) {
  assert.equal(process.version, 'v22.23.4');
  await waitForComparisonSlot();
  const root = mkdtempSync('/tmp/felan-k15-launch.');
  const launcher = join(root, 'daemon');
  const policy = '(version 1) (allow default) (deny network-outbound (remote ip)) (allow network-outbound (remote ip "localhost:*"))';
  const tsHost = fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url));
  const quote = value => `'${value.replaceAll("'", "'\\''")}'`;
  const prefix = `/usr/bin/sandbox-exec -p ${quote(policy)}`;
  // The comparison supplies digests to a command override. The original computes them itself.
  const cmd = binary ? `${quote(binary)} "$@"` : `${quote(process.execPath)} ${quote(tsHost)} "$1" "$2" "$3"`;
  try {
    writeFileSync(launcher, `#!/bin/sh\nexec ${prefix} ${cmd}\n`, { flag: 'wx', mode: 0o700 });
    return await captureScenario(scenario, launcher, 'm1', includeFixture);
  } finally {
    rmSync(root, { recursive: true });
  }
}

async function waitForComparisonSlot() {
  if (compareSlot()) return;
  const nodeRunner = /^\s*(\d+)\s+(?:\S*\/)?node\s+(?!-e\b)(?:\S+\s+)*(?:\S*\/)?(?:tools\/(?:(?:session|cli|acp|tui)-compare|verify)\/run|session-cases\/(k\d+)\/record(?:-bash-foreground-cap)?)\.mjs(?:\s|$)/;
  const shellRunner = /^\s*(\d+)\s+(?:(?:\S*\/)?(?:sh|bash)\s+)?(?:\S*\/)?(?:verify|linux-check)\/run\.sh(?:\s|$)/;
  const deadline = performance.now() + 20 * 60 * 1000;
  let waitingOn;
  for (;;) {
    const rows = execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,args='], { encoding: 'utf8', maxBuffer: 64 << 20, timeout: 5000 });
    // The verification starts this recorder, so the recorder's own ancestors do not hold the slot.
    const own = ownProcesses();
    const other = rows.split('\n').map(line => nodeRunner.exec(line) ?? shellRunner.exec(line)).find(match => match && !own.has(Number(match[1])));
    if (!other) return;
    const [, pid, recorder] = other;
    assert(recorder !== 'k15', `Another K15 recorder is running: PID ${pid}`);
    assert(performance.now() < deadline, `Comparison slot busy for 20 minutes: PID ${pid}`);
    if (waitingOn !== pid) console.log(`Waiting for comparison slot: PID ${pid}`);
    waitingOn = pid;
    await sleep(1000);
  }
}
