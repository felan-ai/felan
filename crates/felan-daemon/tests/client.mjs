import { strict as assert } from 'node:assert';
import { readFileSync, realpathSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { connectLocalIpc } from '../../../original/apps/daemon/dist/client.js';
import { JsonLineDecoder, encodeFrame, parseServerEnvelope } from '../../../original/packages/session-protocol/dist/index.js';
const runtimeDirectory = realpathSync(process.argv[2]);
const root = dirname(dirname(runtimeDirectory));
assert.equal(dirname(root), realpathSync('/tmp'));
assert.equal(runtimeDirectory, join(root, 'rt/runtime'));
assert.equal(process.env.HOME, join(root, 'home'));
assert.equal(process.env.FELAN_AGENT_DIR, join(root, 'rt/agent'));
const uid = process.getuid();
const socket = await connectLocalIpc({ runtimeDirectory, endpoint: join(runtimeDirectory, 'ipc.sock'), uid, principal: String(uid) });
const deadline = setTimeout(() => socket.destroy(Error('No response from Rust stub')), 10000);
try {
    const reference = JSON.parse(readFileSync(new URL('reference.json', import.meta.url), 'utf8'));
    const id = reference.accepted.re;
    socket.write(encodeFrame({ v: 1, id, op: 'prompt', session: 's', params: { text: 'offline' } }));
    const decoder = new JsonLineDecoder();
    const frames = [];
    for await (const chunk of socket)
        frames.push(...decoder.push(chunk));
    decoder.finish();
    assert.deepEqual(frames.map(f => parseServerEnvelope(f, 'prompt')), [reference.accepted]);
    process.stdout.write(JSON.stringify(frames[0]));
}
finally {
    clearTimeout(deadline);
    socket.destroy();
}
