import assert from 'node:assert/strict';
import { Worker } from 'node:worker_threads';

assert.equal(process.version, 'v22.23.4');
const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/', import.meta.url);
const [{ CodemodeSandbox }, { NestedToolCallRunner }] = await Promise.all([
  import(new URL('pi-codemode/dist/runtime/host.js', pi)),
  import(new URL('pi-coding-agent/dist/core/nested-tool-calls.js', pi)),
]);

const trace = [];
const entered = Promise.withResolvers();
const releaseTool = Promise.withResolvers();
const toolEnded = Promise.withResolvers();
const releaseWorker = Promise.withResolvers();
const workerExited = Promise.withResolvers();
const nested = new NestedToolCallRunner({
  getTools: () => [], isSequential: () => false,
  async runToolCall(toolCall, _parent, signal) {
    entered.resolve(signal);
    await releaseTool.promise;
    return { toolCall, result: { content: [] }, isError: false };
  },
  emit(event) {
    trace.push(event.type);
    if (event.type === 'tool_execution_end') toolEnded.resolve();
  },
});
const sandbox = new CodemodeSandbox({
  tools: [{ name: 'hold', execute: (args, { signal }) => nested.execute('parent', 'hold', args, { signal }) }],
  onWorkerStarted: exit => workerExited.resolve(exit),
});
const terminate = Worker.prototype.terminate;
const realSetTimeout = globalThis.setTimeout;
let timeout;
let result;
try {
  Worker.prototype.terminate = function (...args) {
    return releaseWorker.promise.then(() => terminate.apply(this, args));
  };
  try {
    // Arm the real deadline callback, then fire it after the nested tool enters its gate.
    globalThis.setTimeout = fn => { timeout = fn; };
    result = sandbox.execute('text("before timeout"); await tools.hold({});', { timeoutMs: 42 });
  } finally {
    globalThis.setTimeout = realSetTimeout;
  }
  const signal = await entered.promise;
  assert(timeout);
  timeout();
  const outcome = await result;
  trace.push('timeout_result');
  releaseTool.resolve();
  await toolEnded.promise;
  releaseWorker.resolve();
  await workerExited.promise;
  trace.push('worker_exit');
  process.stdout.write(JSON.stringify({ trace, toolAborted: signal.aborted,
    timeout: outcome.error, output: outcome.output }, null, 2) + '\n');
} finally {
  releaseTool.resolve();
  releaseWorker.resolve();
  Worker.prototype.terminate = terminate;
  await sandbox.close();
}
