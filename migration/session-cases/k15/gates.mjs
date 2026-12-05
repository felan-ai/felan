const shellGate = `case "$1" in worker-1|worker-2|main) ;; *) exit 2 ;; esac
: > "ready-$1"
until [ -f "release-$1" ]; do sleep 0.02; done
rm "ready-$1" "release-$1"`;

const workerSession = worker => `$worker${worker}`;
const messages = (worker, count) => ({ waitForMessages: { session: workerSession(worker), count } });

function startWorker(worker, hello) {
  const on = `worker${worker}`, session = workerSession(worker);
  return [
    { on, send: hello },
    { on, send: { op: 'sessions.create', params: { cwd: '$cwd' } }, save: { [on]: 'result.sessionId' } },
    { on, send: { op: 'attach', session, params: { expected: '$identity' } } },
    { on, send: { op: 'prompt', session, params: { text: `Hold fixture worker ${worker}.` } } },
    { on, wait: { 'change.type': 'message.completed', 'change.message.role': 'user' }, save: { [`${on}User`]: 'change.message.entryId' } },
    { on, wait: { 'change.type': 'branch.updated', 'change.branch': `$${on}User` } },
    { on, disconnect: true },
    { release: `run-worker-${worker}` },
    { waitForWorkspaceFile: `ready-worker-${worker}` },
    messages(worker, 3),
  ];
}

function workerCall(worker) {
  return {
    startAfter: `run-worker-${worker}`,
    parts: [{
      tool: 'codemode', id: `hold_${worker}`,
      args: { code: `return await tools.bash({command: 'k15-hold worker-${worker}; printf released'})` },
    }],
    finish: 'tool_calls',
  };
}

const workerReply = worker => ({
  startAfter: `finish-worker-${worker}`,
  parts: [{ text: `Released fixture worker ${worker}.` }],
});

export function withWorkerGates(scenario) {
  const [call, reply] = scenario.provider;
  const hello = scenario.steps[0].send;
  return {
    ...scenario,
    tools: { ...scenario.tools, 'k15-hold': { script: shellGate } },
    transcriptCount: 3,
    steps: [
      ...startWorker(1, hello),
      ...startWorker(2, hello),
      ...scenario.steps,
      { release: 'finish-worker-1' },
      messages(1, 5),
      { releaseWorkspaceFile: 'release-worker-2' },
      { waitForRequests: 6 },
      { release: 'finish-worker-2' },
      messages(2, 5),
    ],
    provider: [workerCall(1), workerCall(2), call, workerReply(1), reply, workerReply(2)],
  };
}
