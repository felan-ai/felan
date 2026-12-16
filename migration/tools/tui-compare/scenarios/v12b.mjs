import { keys, screen } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';
import { tuiFixtureNames } from '../../compare-slot.mjs';

const until = text => ({ wait: { text, timeoutMs: 12000 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };
const idle = { wait: { idle: true, timeoutMs: 12000 } };
const capture = name => [settled, screen(name)];
const reply = text => ({ parts: [{ text }] });
const call = (tool, id, args) => ({ parts: [{ tool, id, args }], finish: 'tool_calls' });
const processSession = '01900000-0000-7000-8000-012345678901';
const processFixtures = `
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';

const cwd = process.cwd();
const root = dirname(cwd);
assert.equal(dirname(root), realpathSync('/tmp'));
assert(${JSON.stringify(tuiFixtureNames())}.includes(basename(root)));
assert.equal(basename(cwd), 'work');
const agent = join(root, 'rt', 'agent');
assert.equal(realpathSync(agent), agent);
const digest = createHash('sha256').update(cwd).digest('hex').slice(0, 12);
const jobs = join(agent, 'storage', 'sessions', '${processSession}', 'background-bash', 'work-' + digest, 'jobs');
for (const [second, label] of [['05', 'amber'], ['06', 'violet']]) {
  const id = 'bash-202201020304' + second + '-abc123';
  const startedAt = Date.parse('2022-01-02T03:04:' + second + 'Z');
  const endedAt = startedAt + 100;
  const dir = join(jobs, id);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, 'info.json'), JSON.stringify({
    id, command: 'print ' + label, cwd, startedAt, updatedAt: endedAt, completedAt: endedAt,
    status: 'completed', exitCode: 0, executionMode: 'detached',
  }), { flag: 'wx' });
  writeFileSync(join(dir, 'output.log'), label + ' ready\\n', { flag: 'wx' });
}
console.log('Process fixtures ready.');
`;

export const original = [
  {
    id: 'v12b-task-navigation',
    legacy: { id: '01900000-0000-7000-8000-012345678900', title: 'Notebook tasks', prompt: 'Plan the notebook work.' },
    taskFixture: true,
    provider: [call('TaskCreate', 'call_archive', { title: 'Archive the note', priority: 4, blocked_by: ['T-AABB01'] }), reply('The archive task is ready.')],
    steps: [
      { prompt: '/resume' }, until('Notebook tasks'), keys('Enter'), until('Plan the notebook work.'), idle,
      { prompt: 'Add the archive task.' }, until('The archive task is ready.'), idle,
      { prompt: '/tasks' }, until('3 matches'), until('Archive the note'), settled,
      keys('Down'), ...capture('second-task'),
      keys('r'), until('3 matches'), ...capture('after-task-refresh'),
      keys('Enter'), until('Task T-AABB02'), ...capture('second-task-detail'),
      keys('BSpace'), until('3 matches'), ...capture('after-task-detail'),
      keys('q'), settled,
    ],
  },
  {
    id: 'v12b-process-navigation',
    legacy: { id: processSession, title: 'Process fixtures', prompt: 'Review process output.' },
    files: { 'seed-processes.mjs': processFixtures },
    steps: [
      { prompt: '/resume' }, until('Process fixtures'), keys('Enter'), until('Review process output.'), idle,
      { prompt: '!!node seed-processes.mjs' }, until('Process fixtures ready.'), idle,
      { prompt: '/processes' }, until('2 shown (0 running on page)'), settled,
      keys('Down'), ...capture('second-process'),
      keys('r'), until('2 shown (0 running on page)'), ...capture('after-process-refresh'),
      keys('Enter'), until('amber ready'), ...capture('second-process-output'),
      keys('BSpace'), until('2 shown (0 running on page)'), ...capture('after-process-output'),
      keys('q'), settled,
    ],
  },
];
export const k4 = [];
export const full = [
  {
    id: 'v12b-savings-navigation',
    steps: [
      { prompt: '/savings' }, until('Felan Code Savings'), until('[1 Overview]'),
      keys('Tab', 'r'), until('[2 Extensions]'), until('[90 days]'), ...capture('savings-extensions'),
      keys('R'), ...capture('after-savings-refresh'),
      keys('Escape'), settled,
      { prompt: '/savings' }, until('[1 Overview]'), until('[30 days]'), ...capture('after-savings-close'),
      keys('Escape'), settled,
    ],
  },
];
