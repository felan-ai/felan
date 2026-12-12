import { fixtureEnvironment, offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createConnection } from 'node:net';
import { createInterface } from 'node:readline';
import { mkdtemp, readFile, access, realpath, rm } from 'node:fs/promises';
import { basename, dirname, resolve, join } from 'node:path';
import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
const [exe, config, dir, mode] = process.argv.slice(2);
assert.equal(process.env.FELAN_AGENT_DIR, join(dir, 'agent'));
assert.equal(process.env.HOME, resolve(dir, '../home'));
const root = dirname(dir);
assert.equal(dirname(root), await realpath('/tmp'));
assert(basename(root).startsWith('c3-'));
assert.equal(await realpath(process.env.HOME), process.env.HOME);
const namespaceId = `cli-${createHash('sha256').update(dir).digest('hex').slice(0,32)}`;
const target = {kind:'isolated', directory:dir, namespaceId, storeRoots:[dir]};
const scratch = await mkdtemp(join(process.env.HOME, 'launch-'));
const env = { ...fixtureEnvironment(process.env), ...offlineEnvironment(scratch) };
const child = spawn(exe, [JSON.stringify(target), '--host-config', config, ...(mode==='foreground'?['--foreground']:[])], {env,stdio:['ignore','pipe','pipe',mode==='foreground'?'ignore':'pipe']});
const exited = once(child, 'exit');
const timer = setTimeout(()=>child.kill('SIGKILL'),30000);
let err='';child.stderr.on('data',x=>{err+=x;});
try {
  if(mode==='foreground') {
    const line=await createInterface({input:child.stdout})[Symbol.asyncIterator]().next();
    assert.equal(line.value, `Felan daemon ${JSON.parse(await readFile(new URL('../../../../apps/daemon/package.json',import.meta.url))).version}: ready`);
    child.kill('SIGTERM');
  } else {
    const channel=child.stdio[3];
    const line=await createInterface({input:channel})[Symbol.asyncIterator]().next();
    assert.ok(!line.done,`startup failed: ${err}`);
    const ready=JSON.parse(line.value);assert.equal(ready.re,'launch');assert.equal(ready.state,'ready');assert.equal(ready.outcome,'accepted');
    assert.equal(ready.identity.namespaceId,namespaceId);assert.deepEqual(ready.identity.rootSet,[dir]);
    const socket=createConnection(join(dir,'runtime/ipc.sock'));await once(socket,'connect');
    const id=randomUUID();socket.write(JSON.stringify({control:1,id,op:'host.status',params:{expected:ready.identity}})+'\n');
    const reply=JSON.parse((await createInterface({input:socket})[Symbol.asyncIterator]().next()).value);
    assert.equal(reply.re,id);assert.deepEqual(reply.identity,ready.identity);assert.equal(reply.state,'ready');assert.equal(reply.outcome,'accepted');assert.equal(reply.supportedProtocol,1);socket.destroy();
    channel.end(Buffer.from(mode==='bad-ack'?[2]:[1]));
    if(mode!=='bad-ack')child.kill('SIGTERM');
  }
  const [code, signal]=await exited;assert.equal(signal,null,err);assert.equal(code,mode==='bad-ack'?1:0,err);
  await assert.rejects(access(join(dir,'runtime/ipc.sock')),{code:'ENOENT'});
} finally {clearTimeout(timer);if(child.exitCode===null && child.signalCode===null){child.kill('SIGKILL');await exited;} await rm(scratch, { recursive: true });}
