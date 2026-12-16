import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const root = await mkdtemp('/tmp/felan-engine-tree-');
try {
  Object.assign(process.env, { HOME: root, FELAN_AGENT_DIR: root, PI_CODING_AGENT_DIR: root });
  const pi = new URL('../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/', import.meta.url);
  const { AgentSession } = await import(new URL('agent-session.js', pi));
  const { SessionManager } = await import(new URL('session-manager.js', pi));
  const timestamp = '2022-01-03T03:04:05.000Z';
  const entries = [
    { type: 'session', id: 'tree-probe', version: 3, cwd: '/project/tree-probe', timestamp },
    { type: 'message', id: 'first', parentId: null, timestamp, message: { role: 'user', content: 'Root', timestamp: 1641179045000 } },
    { type: 'thinking_level_change', id: 'thinking', parentId: 'first', timestamp, thinkingLevel: 'off' },
    { type: 'message', id: 'reply', parentId: 'thinking', timestamp, message: { role: 'assistant', content: [], stopReason: 'stop', timestamp: 1641179045000 } },
    { type: 'message', id: 'question', parentId: 'reply', timestamp, message: { role: 'user', content: 'Question', timestamp: 1641179045000 } },
    { type: 'custom_message', id: 'note', parentId: 'question', timestamp, customType: 'note', content: 'Branch note', display: true },
  ];
  const sessionManager = SessionManager.inMemory(join(root, 'work'), {}, entries);
  const receiver = {
    sessionManager, isStreaming: false, isCompacting: false, _promptPreflightCount: 0,
    _refreshFinalizedContext() {}, _restoreToolsFromTranscript() {}, _resolveIdleWaitIfIdle() {},
  };
  let before, after;
  receiver._extensionRunner = {
    hasHandlers: () => true,
    emit(event) {
      if (event.type === 'session_before_tree') {
        const p = event.preparation;
        before = { target: p.targetId, old: p.oldLeafId, common: p.commonAncestorId, entries: p.entriesToSummarize.map(entry => entry.id) };
      } else {
        after = { old: event.oldLeafId, leaf: event.newLeafId };
      }
    },
  };
  const cases = [];
  for (const target of ['note', 'question', 'reply', 'first']) {
    before = after = null;
    await AgentSession.prototype.navigateTree.call(receiver, target);
    cases.push({ target, before, after, leaf: sessionManager.getLeafId() });
  }
  const output = JSON.stringify({ entries, cases }, null, 2) + '\n';
  const file = new URL('./tree.json', import.meta.url);
  if (process.argv.includes('--write')) await writeFile(file, output);
  else assert.equal(await readFile(file, 'utf8'), output);
  console.log(`${cases.length} tree cases`);
} finally {
  await rm(root, { force: true, recursive: true });
}
