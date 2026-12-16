import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { compareSlot } from '../compare-slot.mjs';

const recorders = [
  ['k15/recording.mjs', 'waitForComparisonSlot', false],
  ['k37/record.mjs', 'checkRunners', true],
  ['k40/record.mjs', 'waitForComparisonSlot', true],
  ['k42/record.mjs', 'waitForComparisonSlot', false],
  ['k45/record.mjs', 'waitForComparisonSlot', true],
  ['k46/record.mjs', 'waitForComparisonSlot', true],
];
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;

for (const [file, name, comm] of recorders) {
  const source = readFileSync(new URL(`../../session-cases/${file}`, import.meta.url), 'utf8');
  const body = source.match(new RegExp(`^async function ${name}\\(\\) \\{\\n([\\s\\S]*?)^\\}`, 'm'))?.[1];
  assert(body, `Missing comparison wait in ${file}`);
  const wait = new AsyncFunction('compareSlot', 'execFileSync', 'ownProcesses', 'existsSync', 'assert', 'sleep', 'until', body);

  test(`${file} skips process and root checks on a comparison slot`, async () => {
    const unexpected = () => assert.fail('A slotted recorder checked global comparison ownership');
    await wait(() => compareSlot({ FELAN_COMPARE_SLOT: '1' }), unexpected, unexpected, unexpected, assert, unexpected, unexpected);
  });

  for (const runner of ['tools/verify/run.mjs', 'tools/verify/run.sh', 'tools/session-compare/run.mjs']) {
    test(`${file} waits for ${runner} without a comparison slot`, async () => {
      const observed = new Error('comparison wait observed');
      const program = runner.endsWith('.sh') ? '/bin/bash' : '/opt/homebrew/bin/node';
      const row = `910001 ${comm ? `${program} ` : ''}${program} /fixture/migration/${runner} full\n`;
      const until = async (...args) => {
        const check = args.find(arg => typeof arg === 'function');
        assert(check);
        assert.equal(await check(), false);
        throw observed;
      };
      await assert.rejects(wait(() => compareSlot({}), () => row, () => new Set(), () => false, assert,
        async () => { throw observed; }, until), error => error === observed);
    });
  }
}
