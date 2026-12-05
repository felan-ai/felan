const item = (id, kind, status, text, more = {}) => ({ id, kind, status, text, sourceId: id, ...more });
const result = (id, text, more) => item(id, 'observation', 'observed', text, more);
const choice = (choice, confidence, probabilities) => ({ type: 'choice', choice, ...(probabilities && { probabilities }), confidence });
const bulky = (tag, count = 80) => `${tag} ${'0123456789 '.repeat(count)}`;

export async function pruneCases(pruneEvidence) {
  const cases = [];
  function add(name, items, answers, extra = {}) {
    cases.push({ name, evidence: { version: 1, items, files: { read: [], modified: [] } }, span: { sources: [] }, context: { trigger: 'manual' }, evaluation: { answers }, ...extra });
  }
  add('grouped obsolete, failures and active prefix', [
    item('request', 'request', 'requested', 'Fix login'),
    item('call', 'tool-call', 'attempted', 'grep', { toolCallId: 'shared', toolName: 'grep' }),
    result('obsolete', bulky('First part'), { toolCallId: 'shared' }),
    result('second', bulky('Second part'), { toolCallId: 'shared' }),
    item('failed', 'observation', 'failed', bulky('Failed')),
    item('partial', 'test', 'partial', bulky('Partial')),
    item('report', 'report', 'completed', 'Checked the request'),
    result('prefix', bulky('Active turn')),
    result('tiny', 'small', { toolName: 'read' }),
  ], { e1: choice('obsolete', 0.9, { exact_contents: 0.1, obsolete: 0.9 }) }, {
    span: { sources: [{ sourceId: 'prefix', section: 'turn_prefix' }] },
    context: { trigger: 'overflow', customInstructions: '  Read this  ', previousSummary: '  Old summary  ' },
  });
  add('ordered choices, exact threshold, never-drop tests and commands', [
    result('tiny', 'abc'),
    result('outcome', bulky('outcome', 50)),
    result('exact', bulky('keep', 60)),
    item('cmd', 'command', 'succeeded', bulky('Completed: pnpm test', 100), { toolName: 'bash' }),
    item('tests', 'test', 'succeeded', bulky('Passed', 90), { toolName: 'bash' }),
    result('multibyte', 'é'.repeat(45)),
    result('low-confidence', bulky('uncertain', 55)),
  ], {}, {
    evaluation: {
      answers: {
        e2: choice('outcome_only', 0.7, { exact_contents: 0.1, outcome_only: 0.8, obsolete: 0.1 }),
        e3: choice('outcome_only', 0.5, { obsolete: -1, outcome_only: 2, exact_contents: 0.35 }),
        e4: choice('obsolete', 0.6), e5: choice('obsolete', 0.9), e6: choice('exact_contents', 1.5), e7: choice('obsolete', 0.59),
      }, metadata: { provider: 'fake', model: 'fixed', usage: { requests: 2, inputTokens: 3, outputTokens: 4, costUsd: 0.001 }, elapsedMs: 16 },
    }, context: { trigger: 'threshold' },
  });
  add('tiny only skips classification', [item('req', 'request', 'requested', 'Fix login'), result('tiny', 'small')], {}, { error: 'classifier should not run' });
  for (const [name, answer] of Object.entries({ bool: { type: 'bool', probability: 0.99 }, score: { type: 'score', score: 1, confidence: 0.99 }, unknown: choice('unknown', 0.99), missing: undefined })) {
    add(`${name} keeps evidence`, [result('obs', bulky('keep'))], answer ? { e1: answer } : {});
  }
  add('provider failure returns unchanged evidence', [result('obs', bulky('keep'))], {}, { error: 'provider failed' });
  add('aborted provider error propagates', [result('obs', bulky('keep'))], {}, { error: 'cancelled', abort: true });
  add('all 80 groups are asked', Array.from({ length: 80 }, (_, i) => result(`obs-${i}`, `x${'a'.repeat(90)}`)), {});
  for (const entry of cases) {
    const abort = new AbortController();
    const requests = [];
    const classify = async (state, questions, signal) => {
      requests.push({ state, questions, signal: signal === abort.signal });
      if (entry.abort) abort.abort();
      if (entry.error) throw new Error(entry.error);
      return entry.evaluation;
    };
    try {
      entry.expected = await pruneEvidence(entry.evidence, entry.span, { classify }, { ...entry.context, signal: abort.signal });
    } catch (error) {
      entry.expectedError = error.message;
    }
    entry.requests = requests;
  }
  return cases;
}
