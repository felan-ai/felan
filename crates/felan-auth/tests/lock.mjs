import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const root = process.argv[2];
const pi = new URL('../../../original/apps/felan/node_modules/@earendil-works/pi-coding-agent/dist/core/auth-storage.js', import.meta.url);
const guard = new URL('../../../original/apps/felan/dist/providers/pi-lock.js', import.meta.url);
const skip = 'Skipping auth lock comparison: built Pi or Felan guard is missing.';
if (!existsSync(pi) || !existsSync(guard)) {
  console.log(skip);
} else {
  let modules;
  try {
    modules = await Promise.all([import(pi.href), import(guard.href)]);
  } catch (error) {
    if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
    console.log(skip);
  }
  if (modules) await interleave(...modules);
}

async function interleave({ AuthStorage }, { installPiAsyncFileLockGuard }) {
  installPiAsyncFileLockGuard();
  const actual = AuthStorage.create(join(root, 'auth.json'));
  const oraclePath = join(root, 'oracle.json');
  const oracle = AuthStorage.create(oraclePath);
  const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
  const commands = input[Symbol.asyncIterator]();
  const receive = async (command) => assert.equal((await commands.next()).value, command);
  const initial = { type: 'oauth', access: 'fixture-initial', refresh: 'fixture-refresh', expires: 0 };
  const replace = (access) => async (current) => ({ ...current, access });
  const key = (key) => ({ type: 'api_key', key });
  try {
    for (const storage of [actual, oracle]) {
      await storage.modify('rotation', async () => initial);
      await storage.modify('other', async () => key('fixture-unchanged'));
    }
    console.log('ready');

    await receive('contend');
    const contested = actual.modify('rotation', async (current) => {
      assert.equal(current.access, 'fixture-rust');
      return replace('fixture-pi')(current);
    });
    console.log('contending');
    await contested;
    await oracle.modify('rotation', replace('fixture-rust'));
    await oracle.modify('rotation', replace('fixture-pi'));
    console.log('pi-wrote');

    await receive('hold');
    await actual.modify('other', async (current) => {
      assert.deepEqual(current, key('fixture-unchanged'));
      console.log('pi-holding');
      await receive('resume-pi');
      return key('fixture-pi');
    });
    await oracle.modify('other', async () => key('fixture-pi'));
    await oracle.modify('other', async () => key('fixture-rust'));
    console.log('pi-released');

    await receive('verify');
    assert.equal(await readFile(join(root, 'auth.json'), 'utf8'), await readFile(oraclePath, 'utf8'));
    console.log('done');
  } finally {
    input.close();
  }
}
