const model = (id) => ({
  id,
  provider: 'fixture',
  name: `Model ${id}`,
  input: ['text'],
  maxTokens: 512,
  reasoning: false,
});
const close = { id: 'close' };
const synthesize = { id: 'synthesize', values: { instruction: 'Use evidence.', model: 'fixture/one' } };
const original = {
  view: [
    { id: 'search', values: { query: 'fixture' } },
    { id: 'clear' },
    { id: 'participant', itemId: 'model-1' },
    { id: 'participant', itemId: 'model-0' },
    { id: 'comparison', itemId: 'model-2' },
    { id: 'save' },
  ],
  document: [{ id: 'retry-comparison' }, synthesize, { id: 'retry-synthesis' }, close],
};
const scenarios = [
  { name: 'reopen review', document: [close, close], commands: ['Question?', ''] },
  {
    name: 'retry comparison',
    fail: { 3: 'Comparison unavailable' },
    document: [{ id: 'retry-comparison' }, synthesize, close],
  },
  {
    name: 'retry failed participant and synthesis',
    fail: { 1: 'Provider unavailable', 5: 'Synthesis unavailable' },
    document: [{ id: 'retry-participants' }, synthesize, { id: 'retry-synthesis' }, close],
  },
  {
    name: 'partial panel',
    participants: ['fixture/one', 'fixture/two', 'fixture/three'],
    catalogue: ['one', 'two', 'three', 'judge'],
    fail: { 2: 'Provider unavailable' },
    document: [close],
  },
  { name: 'new prompt after synthesis', document: [synthesize, close], commands: ['Question?', ''] },
  { name: 'defer confirmation', confirmation: 'deferred' },
  { name: 'decline confirmation', confirmation: 'cancel' },
  { name: 'unavailable UI', confirmation: 'unavailable' },
  { name: 'model removed after selection', dropAfter: 2, document: [close] },
  { name: 'one available model', catalogue: ['one'], commands: ['/fusion-models'] },
  { name: 'overlong prompt', commands: ['overlong'] },
  { name: 'invalid newest branch entry', document: [close], commands: ['Question?', 'malformed entry', ''] },
  ...['configuration persistence is unsupported', 'host policy denied the write'].map((writeError) => ({
    name: `save failure: ${writeError}`,
    writeError,
    commands: ['/fusion-models'],
    view: [{ id: 'cancel', reject: [{ id: 'save' }] }],
  })),
  {
    name: 'recover unavailable lineup',
    participants: ['other/x', 'other/y'],
    comparison: 'other/z',
    commands: ['/fusion-models'],
    view: [
      { id: 'participant', itemId: 'model-0', reject: [{ id: 'save' }] },
      {
        id: 'participant',
        itemId: 'model-1',
        reject: [{ id: 'participant', itemId: 'model-0' }, { id: 'comparison', itemId: 'model-2' }],
      },
      { id: 'participant', itemId: 'model-3' },
      { id: 'participant', itemId: 'model-4' },
      { id: 'comparison', itemId: 'model-5' },
      { id: 'save' },
    ],
  },
  {
    name: 'paginated lineup',
    catalogue: Array.from({ length: 85 }, (_, i) => `model-${i}`),
    participants: [],
    comparison: 'fixture/model-84',
    commands: ['/fusion-models', 'Question?'],
    confirmation: 'cancel',
    view: [
      { id: 'participant', itemId: 'model-0' },
      { id: 'participant', itemId: 'model-1' },
      { id: 'next' },
      { id: 'next' },
      { id: 'comparison', itemId: 'model-84' },
      { id: 'search', values: { query: 'model-0' } },
      { id: 'search', values: { query: 'model-1' } },
      { id: 'save', reject: [{ id: 'save', stale: true }] },
    ],
  },
  {
    name: 'validate review actions',
    document: [{
      id: 'synthesize',
      values: { model: 'fixture/not-available' },
      reject: [{ id: 'close', foreign: true }, { id: 'synthesize', values: { extra: 'not declared' } }],
    }, close],
  },
  { name: 'cancel panel', gate: 'panel' },
  { name: 'shutdown during panel', gate: 'shutdown' },
  { name: 'cancel synthesis', gate: 'synthesis', document: [synthesize, close] },
  { name: 'await save', gate: 'write', view: [{ id: 'save' }], commands: ['/fusion-models'] },
  { name: 'shutdown during presentation', gate: 'presentation' },
  { name: 'cancel synthesis action', gate: 'action', document: [{ ...synthesize, abort: true }, close] },
  {
    name: 'bounded panel',
    participants: ['fixture/one', 'fixture/two', 'fixture/three'],
    catalogue: ['one', 'two', 'three', 'judge'],
    commands: ['  Question?  '],
    document: [synthesize, close],
    bounded: true,
  },
  {
    name: 'inherited comparison and nested model IDs',
    participants: ['fixture/nested/one', 'fixture/two'],
    catalogue: ['nested/one', 'two', 'judge'],
    comparison: 'inherit',
    document: [close],
  },
  { name: 'no current comparison', comparison: 'inherit', noCurrent: true, view: [{ id: 'cancel' }] },
];
async function session(pkg, spec, record) {
  const ctx = {
    isIdle: () => true,
    model: spec.noCurrent ? undefined : model('judge'),
    sessionManager: { getBranch: () => entries.map(([customType, data]) => ({ type: 'custom', customType, data })) },
  };
  const config = {
    ...pkg.DEFAULT_FUSION_CONFIG,
    participants: spec.participants ?? ['fixture/one', 'fixture/two'],
    fusionModel: spec.comparison ?? 'fixture/judge',
    ...spec.bounded && { maxOutputChars: 1000, concurrency: 2 },
  };
  const commands = {},
    hooks = {},
    forms = [],
    events = [],
    requests = [],
    elements = [],
    entries = [],
    writes = [],
    messages = [],
    rejections = [];
  const plan = { view: spec.view ?? [], document: spec.document ?? [] };
  const actions = structuredClone(plan);
  const entered = Promise.withResolvers(),
    release = Promise.withResolvers(),
    blocked = [],
    checkpoints = [],
    closed = [];
  const actionControl = new AbortController();
  let models, cancelProgress, lookups = 0, active = 0, peak = 0;
  const pi = {
    config,
    services: { get: () => models },
    registerCommand: (name, c) => commands[name] = c,
    on: (name, h) => hooks[name] = h,
    appendEntry: (t, v) => entries.push([t, v]),
    updateConfig: async (patch) => {
      writes.push(patch);
      if (spec.gate === 'write') {
        entered.resolve();
        await release.promise;
      }
      if (spec.writeError) throw Error(spec.writeError);
    },
    sendMessage: (message, options) => messages.push([message, options]),
    ui: {
      notify: async (v) => events.push(v),
      request: async (form) => {
        forms.push(form);
        if (form.actions[0].id !== 'compare' || spec.confirmation === 'deferred') {
          return { state: 'deferred', interactionId: 'interaction-1' };
        }
        if (spec.confirmation === 'unavailable') return { state: 'cancelled', reason: 'unsupported' };
        const a = form.actions.find((a) => a.id === (spec.confirmation ?? 'compare'));
        return { state: 'answered', answer: { kind: 'form', actionId: a.id, outcome: a.outcome, values: {} } };
      },
      present: async (v, opts) => {
        if (v.kind === 'progress') {
          cancelProgress = () =>
            opts.onAction(
              { elementId: v.id, revision: v.revision, actionId: 'cancel', outcome: 'cancel', values: {} },
              { signal: new AbortController().signal },
            );
          if (spec.gate === 'presentation') {
            entered.resolve();
            await release.promise;
          }
        }
        const note = (value) => {
          elements.push({ ...value, id: 'element' });
          if (!['document', 'view'].includes(value.kind) || !value.actions.length) return;
          const step = actions[value.kind].shift();
          const a = value.actions.find((a) => a.id === step?.id);
          if (!a) throw Error(`${spec.name}: unexpected ${value.kind} action ${step?.id}`);
          const dispatch = (input) =>
            opts.onAction({
              elementId: input.foreign ? 'foreign' : value.id,
              revision: value.revision - (input.stale ? 1 : 0),
              actionId: input.id,
              outcome: value.actions.find((a) => a.id === input.id)?.outcome ?? 'submit',
              values: input.values ?? {},
              ...(input.itemId ? { itemId: input.itemId } : {}),
            }, { signal: input.abort ? actionControl.signal : new AbortController().signal });
          setImmediate(async () => {
            for (const bad of step.reject ?? []) {
              let reason;
              try {
                await dispatch(bad);
              } catch (error) {
                reason = error.message;
              }
              if (!reason) throw Error(`${spec.name}: accepted ${bad.id}`);
              rejections.push(reason);
            }
            if (step.abort) {
              try {
                await dispatch(step);
                throw Error('Cancelled action fulfilled');
              } catch (error) {
                if (error.name !== 'AbortError') throw error;
                rejections.push(error.message);
              }
            } else await dispatch(step);
          });
        };
        note(v);
        return {
          update: async (v) => note(v),
          close: async () => {
            closed.push(v.kind);
          },
        };
      },
    },
  };
  await pkg.default(pi);
  await commands.fusion.handler('test', ctx);
  models = {
    getAvailable: async () => {
      const ids = spec.catalogue ?? ['one', 'two', 'judge'];
      return (++lookups > spec.dropAfter ? ids.filter((id) => id !== 'one') : ids).map(model);
    },
    completeSimple: async (m, c, o) => {
      requests.push({
        model: m,
        prompt: c.messages[0].content,
        systemPrompt: c.systemPrompt,
        maxTokens: o.maxTokens,
        reasoning: o.reasoning,
      });
      if (
        (['panel', 'shutdown'].includes(spec.gate) && requests.length <= 2) ||
        (['synthesis', 'action'].includes(spec.gate) && requests.length === 4)
      ) {
        blocked.push(o.signal);
        if (requests.length >= 2) entered.resolve();
        await release.promise;
      }
      if (spec.bounded) {
        active++;
        peak = Math.max(peak, active);
        await new Promise(setImmediate);
        active--;
      }
      if (spec.fail?.[requests.length]) throw Error(spec.fail[requests.length]);
      return {
        provider: m.provider,
        model: m.id,
        content: [{ type: 'text', text: spec.bounded && m.id === 'one' ? 'a'.repeat(1500) : `answer: ${m.id}` }],
        stopReason: 'stop',
        usage: { input: 1, output: 2, totalTokens: 3, cost: { total: 0 } },
      };
    },
  };
  await pkg.default(pi);
  await commands.fusion.handler('', { ...ctx, isIdle: () => false });
  const clock = Date.now;
  Date.now = () => 2000;
  try {
    for (const input of spec.commands ?? ['Question?']) {
      if (input === 'malformed entry') {
        pi.appendEntry(pkg.FUSION_STATE_ENTRY, { prompt: 'malformed' });
        continue;
      }
      const work = input === '/fusion-models'
        ? commands['fusion-models'].handler('', ctx)
        : commands.fusion.handler(input === 'overlong' ? 'x'.repeat(20001) : input, ctx);
      if (spec.gate) {
        await entered.promise;
        let stop;
        if (['presentation', 'shutdown'].includes(spec.gate)) stop = hooks.session_shutdown({}, ctx);
        if (spec.gate === 'action') actionControl.abort();
        if (['panel', 'synthesis'].includes(spec.gate)) await cancelProgress();
        checkpoints.push({ aborted: blocked.map((s) => s.aborted), entries: entries.length, closed: [...closed] });
        release.resolve();
        await stop;
      }
      await work;
    }
  } finally {
    Date.now = clock;
  }
  for (const name of Object.keys(hooks)) await hooks[name]({}, ctx);
  let shutdownError;
  try {
    await commands.fusion.handler('', ctx);
  } catch (e) {
    shutdownError = e.message;
  }
  if (actions.document.length || actions.view.length) throw Error(`Unconsumed actions: ${spec.name}`);
  if (record) {
    await record('../src/declarations.json', {
      commands: Object.entries(commands).map(([name, { description }]) => ({ name, description })),
      hooks: Object.keys(hooks),
    });
    const [picker, progress, document] = ['view', 'progress', 'document'].map((kind) =>
      elements.find((v) => v.kind === kind)
    );
    await record('../src/ui.json', {
      prompt: forms[0],
      confirm: { ...forms[1], markdown: '' },
      picker: { ...picker, id: '', revision: 0, items: [], fallback: '' },
      progress: { ...progress, id: '', revision: 0, label: '', fallback: '' },
      document: { ...document, id: '', revision: 0, title: '', markdown: '' },
    });
  }
  return {
    requests,
    forms,
    events,
    elements,
    entries,
    writes,
    messages,
    plan,
    shutdownError,
    rejections,
    closed,
    checkpoints,
    peak,
  };
}
export async function collect(pkg, record) {
  const { fusionReviewPages } = await import('../../../original/packages/ext-fusion/dist/generic-ui.js');
  const base = await session(pkg, { ...original, commands: ['', '/fusion-models', 'Question?'] }, record);
  await record('session.json', base);
  const runs = [];
  for (const spec of scenarios) runs.push({ spec, ...await session(pkg, spec) });
  await record('scenarios.json', runs);
  const { entries } = base;
  const review = entries.find(([type]) => type === pkg.FUSION_STATE_ENTRY)[1];
  const examples = [review, {
    ...review,
    answers: [{ ...review.answers[0], text: '<&` *_{}[]()#+.!|~-\u001b\n你好' }, {
      ...review.answers[1],
      truncated: true,
    }],
    failures: [{ model: 'other', message: 'bad' }],
  }, { ...review, answers: [], comparison: undefined }];
  await record(
    'reviews.json',
    examples.map((review) => ({
      review,
      valid: !!pkg.validateFusionReview(review),
      pages: fusionReviewPages(review),
      compare: pkg.buildComparisonPrompt(review.prompt, review.answers),
      fuse: pkg.buildFusionPrompt(review),
      custom: pkg.buildFusionPrompt(review, 'Use evidence.'),
    })),
  );
  const { fusionReviewBytes } = await import('../../../original/packages/ext-fusion/dist/review-data.js');
  const bounds = [];
  for (
    const name of [
      'negative duration',
      'oversized prompt',
      'oversized answer',
      'large Unicode',
      'oversized Unicode',
      'escaped paginated review',
      'unknown usage',
    ]
  ) {
    const r = structuredClone(review);
    if (name === 'negative duration') r.answers[0].durationMs = -1;
    if (name === 'oversized prompt') r.prompt = 'x'.repeat(20001);
    if (name === 'oversized answer') r.answers[0].text = 'x'.repeat(50001);
    if (name.includes('Unicode')) {
      for (const a of r.answers) a.text = '界'.repeat(name === 'large Unicode' ? 30000 : 45000);
    }
    if (name === 'escaped paginated review') {
      for (const a of [...r.answers, r.comparison]) {
        a.text = '<script>[link](file:///private)\u001b[31m' + '界'.repeat(12000);
      }
    }
    if (name === 'unknown usage') { for (const a of [...r.answers, r.comparison]) delete a.usage; }
    const valid = !!pkg.validateFusionReview(r);
    function pack(text) {
      return text.split(/(界{16,}|x{16,})/u).filter(Boolean).map((part) =>
        /^(界{16,}|x{16,})$/u.test(part) ? { char: part[0], count: part.length } : part
      );
    }
    const wire = JSON.parse(
      JSON.stringify(r, (_, v) => typeof v === 'string' && v.length > 1000 ? { runs: pack(v) } : v),
    );
    bounds.push({
      name,
      review: wire,
      bytes: fusionReviewBytes(r),
      valid,
      ...valid && { pages: fusionReviewPages(r).map(pack) },
    });
  }
  await record('boundaries.json', bounds);
  await record('defaults.json', pkg.DEFAULT_FUSION_CONFIG);
  const cases = [];
  for (
    const [k, vs] of Object.entries({
      participants: [[], ['p/a', 'p/a'], [1], ['x'], ['p/a/b'], Array(9).fill('a'), ['p/a/b', 'p/c']],
      fusionModel: ['p/a/b', 'p/a', 'inherit', 'x'],
      concurrency: [1, 8, 0, 9, 1.5],
      timeoutSeconds: [10, 600, 0, 601],
      maxOutputChars: [1000, 50000, 999, 50001],
    })
  ) for (const input of vs) cases.push({ key: k, input, error: pkg.FUSION_CONFIG.fields[k].validate(input) });
  await record('config.json', cases);
}
