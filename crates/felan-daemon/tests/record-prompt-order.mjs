import assert from 'node:assert/strict';
import { watch } from 'node:fs';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const mode = process.env.K53_PROMPT_ORDER;
if (mode) {
  const { AgentSession } = await import('../../../original/packages/agent-core/dist/index.js');
  const prompt = AgentSession.prototype.prompt;
  AgentSession.prototype.prompt = function (...args) {
    const runner = this._extensionRunner;
    const emit = runner.emitBeforeAgentStart;
    runner.emitBeforeAgentStart = async function (...args) {
      const result = await emit.apply(this, args);
      assert(result.systemPromptOptions.selectedTools.includes('codemode'));
      const cwd = result.systemPromptOptions.cwd;
      if (mode === 'gated') {
        await new Promise((resolve, reject) => {
          const gate = watch(cwd, (_event, file) => {
            if (file !== 'release-prompt') return;
            gate.close();
            resolve();
          });
          gate.on('error', reject);
          writeFile(join(cwd, 'prompt-hook-entered'), '', { flag: 'wx' }).catch(reject);
        });
      }
      return result;
    };
    return prompt.apply(this, args);
  };
} else {
  const { captureScenario } = await import('../../../migration/tools/session-compare/capture.mjs');
  assert.equal(process.version, 'v22.23.4');
  const root = await mkdtemp('/tmp/felan-prompt-order.');
  const path = join(root, 'daemon');
  const host = fileURLToPath(new URL('../../../original/apps/felan/dist/daemon-host.js', import.meta.url));
  const policy = '(version 1) (allow default) (deny network-outbound (remote ip)) (allow network-outbound (remote ip "localhost:*"))';
  const quote = value => `'${value.replaceAll("'", "'\\''")}'`;
  try {
    const orders = {};
    for (const kind of ['immediate', 'gated']) {
      await writeFile(path,
        `#!/bin/sh\nexport K53_PROMPT_ORDER=${kind}\nexec /usr/bin/sandbox-exec -p ${quote(policy)} ${quote(process.execPath)} --import ${quote(import.meta.url)} ${quote(host)} "$1" "$2" "$3"\n`,
        { mode: 0o700 });
      const files = await captureScenario({
        tools: {},
        model: { hostConfig: new URL('../../../migration/session-cases/host.k15.json', import.meta.url),
          settings: { codemode: { mode: 'on' }, felanThinking: { dynamic: false } } },
        steps: [
          { send: { op: 'hello', params: { clientVersion: '$version', protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [], target: '$target' } } },
          { send: { op: 'sessions.create', params: { cwd: '$cwd' } }, save: { session: 'result.sessionId' } },
          { send: { op: 'attach', session: '$session', params: { expected: '$identity' } } },
          { send: { op: 'prompt', session: '$session', params: { text: 'Reply hello.' } }, save: { run: 'result.runId' } },
          ...kind === 'gated' ? [{ waitForWorkspaceFile: 'prompt-hook-entered' }, { releaseWorkspaceFile: 'release-prompt' }] : [],
          { wait: { 'change.type': 'run.updated', 'change.run.id': '$run', 'change.run.state': 'idle' } },
        ],
        provider: [{ parts: [{ text: 'Hello.' }] }],
      }, path, 'm1');
      const frames = files['server-frames.jsonl'].trim().split('\n').map(line => JSON.parse(line).frame);
      const reply = frames.find(frame => frame.result?.runId && frame.outcome === 'accepted');
      assert(reply);
      const starts = frames.filter(frame => frame.change?.type === 'run.updated' &&
        frame.change.run.id === reply.result.runId && frame.change.run.state === 'running');
      assert.equal(starts.length, 2);
      orders[kind] = frames.indexOf(starts[1]) < frames.indexOf(reply)
        ? ['worker', 'reply'] : ['reply', 'worker'];
    }
    process.stdout.write(JSON.stringify(orders, null, 2) + '\n');
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}
