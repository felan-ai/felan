import { appendFileSync, realpathSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { Socket } from 'node:net';
import { ChildProcess } from 'node:child_process';
import assert from 'node:assert/strict';

const dir = process.argv[process.argv.indexOf('--daemon-runtime') + 1];
assert.equal(dir, dirname(process.env.FELAN_AGENT_DIR));
assert.equal(dirname(dir), dirname(realpathSync(process.env.HOME)));
assert.equal(dirname(dirname(dir)), realpathSync('/tmp'));
const write = Socket.prototype.write, emit = Socket.prototype.emit, flows = new WeakMap();
let count = 0;
function record(flow, side, chunk) {
  const b = Buffer.concat([flow[side], Buffer.from(chunk)]);
  let at = 0, end;
  while ((end = b.indexOf(10, at)) !== -1) {
    const line = b.subarray(at, end).toString(), frame = JSON.parse(line);
    at = end + 1;
    if (side === 'client' && frame.op === 'hello') {
      assert.deepEqual(frame.params.target, { kind: 'isolated', runtimeDir: join(dir, 'runtime'), fixtureRoot: dir });
    }
    if (
      side === 'client' &&
      (['host.stop', 'host.restart'].includes(frame.op) || frame.control && frame.op !== 'host.status')
    ) throw Error('CLI tried to replace the reference daemon');
    appendFileSync(join(dirname(dir), side + '.jsonl'), `{"connection":${JSON.stringify(flow.id)},"frame":${line}}\n`);
  }
  flow[side] = b.subarray(at);
}
Socket.prototype.write = function (chunk, ...rest) {
  let flow = flows.get(this);
  if (
    !flow && this !== process.stdout && this !== process.stderr &&
    /^[{]/.test(Buffer.from(chunk).toString('utf8', 0, 1))
  ) {
    flow = { id: `cli${++count}`, client: Buffer.alloc(0), server: Buffer.alloc(0) };
    flows.set(this, flow);
  }
  if (flow) record(flow, 'client', chunk);
  return write.call(this, chunk, ...rest);
};
Socket.prototype.emit = function (name, ...args) {
  if (name === 'data' && flows.has(this)) record(flows.get(this), 'server', args[0]);
  return emit.call(this, name, ...args);
};
const spawn = ChildProcess.prototype.spawn;
ChildProcess.prototype.spawn = function (options) {
  if (options.args?.some((arg) => arg.includes('daemon-host.js'))) throw Error('CLI tried to launch another daemon');
  return spawn.call(this, options);
};
