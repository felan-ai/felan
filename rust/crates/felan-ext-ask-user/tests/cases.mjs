export async function collect(pkg, extension, declaration) {
  const load = (name) => import(new URL(`dist/${name}.js`, pkg));
  const data = await load('data');
  const core = await load('index');
  const { createUiAskUserHost } = await load('ui');
  const capture = (f) => {
    try {
      return { value: f() };
    } catch (e) {
      return { error: e.message };
    }
  };
  const q = { question: 'Choose?', options: ['One', 'Two'], allowComment: true };
  const wizard = {
    questions: [
      {
        question: 'Pick one?',
        header: 'Scope',
        options: [{ title: 'One', description: 'First option' }, 'Two'],
        allowFreeform: false,
      },
      { question: 'Pick several?', options: ['One', 'Two'], allowMultiple: true, allowComment: true },
      { question: 'Which approach?', options: ['Default'] },
      { question: 'Anything else?' },
    ],
  };
  const simple = { question: 'Continue?' };
  const selection = (selections, comment) => ({
    kind: 'selection',
    selections,
    ...(comment === undefined ? {} : { comment }),
  });
  const written = (text) => ({ kind: 'freeform', text });
  const answer = (response, id = 'q1') => ({ questionId: id, response });
  const envelope = (values, action = 'submit') => ({
    kind: 'form',
    actionId: action,
    outcome: action,
    values,
  });
  const answered = (values) => ({ state: 'answered', answer: envelope(values) });
  const wizardAnswers = [
    answer(selection(['Two'])),
    answer(selection(['One', 'Two'], 'Both.'), 'q2'),
    answer(written('Another approach.'), 'q3'),
    answer(null, 'q4'),
  ];
  const inputs = [
    simple,
    {
      ...simple,
      displayMode: 'inline',
      singleSelectLayout: 'auto',
      overlayToggleKey: 'alt+x',
      commentToggleKey: 'ctrl+x',
    },
    {
      context: ' Shared context ',
      options: [' Alpha ', { title: 'Beta', description: ' Second ' }],
      allowComment: true,
      singleSelectLayout: 'list',
      questions: [{ question: ' First? ', header: ' Scope ' }, {
        question: 'Second?',
        allowMultiple: true,
        allowFreeform: false,
      }],
    },
    {
      question: 'Pick?',
      options: [
        ' Legacy string ',
        7,
        false,
        { label: 'Label alias', description: ' Detail ' },
        { text: 'Text alias' },
        { value: 'Value alias' },
        { name: 'Name alias' },
        { option: 'Option alias' },
      ],
    },
    {
      ...simple,
      options: ['Legacy', { label: 'Alias' }, false],
      questions: [{ question: 'Nested?', options: [{ text: 'Nested alias' }] }],
    },
    { ...simple, options: [{ label: 'Valid' }, {}] },
    {},
    { questions: [] },
    { questions: Array(5).fill(simple) },
    { questions: [simple, simple] },
    { ...simple, timeout: 0 },
    { ...simple, timeout: 0.5 },
    { ...simple, options: ['A', 'a'] },
    { ...simple, allowFreeform: false },
  ];
  const normalization = inputs.map((input) => ({
    input,
    result: core.normalizeAskUserRequest(input),
    prepared: declaration.prepareArguments(input),
  }));
  const options = [
    null,
    [],
    {},
    '',
    '\ufeff',
    '  ok  ',
    '\u0085',
    false,
    true,
    1e-8,
    1e20,
    1e21,
    { title: ' ', label: 3, description: ' x ' },
    { name: false },
    { option: {} },
  ].map((input) => ({ input, result: data.normalizeAskUserOption(input) ?? null }));
  const forms = [];
  async function formCase(input, override) {
    const questions = override ?? core.normalizeAskUserRequest(input).value.questions;
    let form;
    await createUiAskUserHost({
      request: async (f) => {
        form = f;
        return { state: 'deferred', interactionId: 'test' };
      },
    }).ask({ questions }, { signal: new AbortController().signal });
    const source = {
      ...(override ? { questions: override } : { input }),
      form,
      reads: [],
      encodes: [],
      decodes: [],
    };
    const { hint: _hint, ...generic } = form;
    source.withoutHint = data.readAskUserForm(generic);
    forms.push(source);
    function read(patch) {
      const f = { ...form, ...patch };
      source.reads.push({ patch, result: data.readAskUserForm(f) });
    }
    function decode(a) {
      source.decodes.push({ answer: a, result: capture(() => data.decodeAskUserFormAnswer(questions, a)) });
    }
    function encode(answers, patch) {
      const result = capture(() => data.encodeAskUserFormAnswer({ ...form, ...patch }, answers));
      source.encodes.push({ answers, ...(patch && { patch }), result });
      if (result.value) decode(result.value);
    }
    read({});
    read({ markdown: 'No question text here.' });
    encode(null);
    return { read, decode, encode, questions, form, source };
  }
  const one = await formCase({
    question: 'Pick one?',
    header: 'Scope',
    context: 'Line one\n\n## Literal heading',
    options: [{ title: 'One: [literal]', description: 'More\n\n- literal details' }, 'Two'],
    allowFreeform: false,
  });
  one.encode([answer(selection(['One: [literal]']))]);
  const many = await formCase({ ...q, allowMultiple: true, allowFreeform: false });
  many.encode([answer(selection(['Two', 'One']))]);
  const free = await formCase(simple);
  free.encode([answer(written(' A written answer\nwith whitespace '))]);
  const mixed = await formCase(q);
  mixed.encode([answer(selection(['Two'], 'Because\nthis fits.'))]);
  const character = '😀', count = 8193;
  mixed.source.longFreeform = {
    character,
    count,
    result: capture(() =>
      data.encodeAskUserFormAnswer(mixed.form, [answer(written(character.repeat(count)))])
    ),
  };
  const w = await formCase(wizard);
  w.encode(wizardAnswers);
  w.encode(wizardAnswers.slice(0, 3));
  await formCase({
    questions: [{
      header: 'Scope',
      question: 'Pick?',
      options: ['One', 'Two'],
      allowMultiple: true,
      allowComment: true,
    }, { header: 'Notes', question: 'Why?' }],
  });
  const custom = await formCase(null, ['first', 'second'].map((id) => ({ ...one.questions[0], id })));
  custom.encode([answer(selection(['Two']), 'second')]);
  one.read({ hint: null });
  one.read({ hint: { id: 'ask-user.wizard', version: '1' } });
  one.read({ hint: { ...data.ASK_USER_FORM_HINT, id: 'other' } });
  const question = one.questions[0];
  for (
    const payload of [
      undefined,
      null,
      [],
      {},
      { questions: [] },
      { questions: [question, question] },
      { questions: [{ ...question, allowFreeform: 'yes' }] },
      { questions: [{ ...question, header: '' }] },
      { questions: [{ ...question, options: [{ title: 'Same' }, { title: 'Same' }] }] },
      { questions: [{ ...question, unknown: true }] },
      { questions: one.questions, unknown: true },
      { questions: [{ ...question, id: 'q4' }] },
    ]
  ) one.read({ hint: { ...data.ASK_USER_FORM_HINT, data: payload } });
  one.read({
    hint: { ...one.form.hint, data: { questions: [Object.fromEntries(Object.entries(question).reverse())] } },
  });
  one.read({
    input: { fields: one.form.input.fields.map((f) => Object.fromEntries(Object.entries(f).reverse())) },
  });
  const fields = mixed.form.input.fields, actions = mixed.form.actions;
  for (
    const changed of [
      [],
      fields.slice(1),
      [...fields].reverse(),
      fields.map((f) => ({ ...f, required: !f.required })),
      fields.map((f) =>
        f.id.endsWith('.selection')
          ? { ...f, options: f.options.map((o) => ({ ...o, label: 'Different' })) }
          : f
      ),
      fields.map((f) => f.kind === 'string' ? { ...f, maxLength: 1 } : f),
    ]
  ) mixed.read({ input: { fields: changed } });
  for (
    const changed of [
      [],
      actions.slice(1),
      actions.slice(0, 1),
      actions.map((a) => ({ ...a, outcome: a.outcome === 'submit' ? 'cancel' : 'submit' })),
      actions.map((a) => ({ ...a, target: 'item' })),
    ]
  ) mixed.read({ actions: changed });
  mixed.encode(null, { input: { fields: [] } });
  const s = selection(['One']);
  for (
    const answers of [
      [],
      [answer(null)],
      [answer(s, 'q2')],
      [answer(s), answer(s)],
      ...[
        selection(['Unknown']),
        selection([]),
        selection(['One', 'Two']),
        selection(['One', 'One']),
        { ...s, text: 'Both' },
        { ...written('Text'), selections: ['One'] },
        { ...written('Text'), comment: 'No' },
        written(''),
        written('   '),
        written('Other'),
      ].map((r) => [answer(r)]),
    ]
  ) mixed.encode(answers);
  one.encode([answer(written('Other'))]);
  one.encode([answer(selection(['Two'], 'No'))]);
  w.decode(envelope(Object.fromEntries(w.questions.map((q) => [`${q.id}.mode`, 'skip']))));
  w.decode(envelope({ 'q1.text': 'No' }, 'cancel'));
  w.decode({ ...envelope({}, 'cancel'), actionId: 'unknown' });
  const hostCases = [];
  async function host(input, outcome, progress = [], abort, failure) {
    const updates = [], seen = [];
    const controller = new AbortController();
    if (abort === 'before') controller.abort();
    let tool;
    core.createAskUserExtension({
      ask: async (req, ctx) => {
        seen.push({ request: req, requestId: ctx.requestId, sessionId: ctx.sessionId });
        for (const p of progress) ctx.reportProgress(p);
        if (abort === 'during') {
          controller.abort();
          return new Promise(() => {});
        }
        if (abort === 'immediate') controller.abort();
        if (failure) throw Error(failure);
        return outcome;
      },
    })({ registerCapability() {}, registerTool: (t) => tool = t });
    const result = await tool.execute('call', input, controller.signal, (u) => updates.push(u), {
      sessionManager: { getSessionId: () => 'session-1' },
    });
    hostCases.push({ input, outcome, progress, abort, failure, seen, updates, result });
  }
  const answeredHost = (...answers) => ({ status: 'answered', answers });
  for (const input of inputs.slice(0, 2)) await host(input, answeredHost(answer(written('answer'))));
  await host(q, answeredHost(answer(selection([' two ', 'Two'], ' because '))), [null, [answer(null)], [
    answer(s, 'absent'),
  ], [answer(selection(['Two']))]]);
  for (
    const outcome of [
      { status: 'cancelled', reason: 'user' },
      { status: 'cancelled', reason: 'unavailable', message: 'No UI' },
      { status: 'deferred', message: 'Output <no_response/>.', interactionId: ' ask-12 ' },
      { status: 'deferred' },
      { status: 'cancelled', reason: ['abort'] },
      { status: 'cancelled', reason: 'invalid' },
      { status: 'cancelled', reason: 'abort', message: null },
      { status: 'deferred', message: ' ', interactionId: 'id' },
      {},
      { status: 'invalid' },
      answeredHost(answer(null)),
      answeredHost(answer(s, 'unknown')),
      answeredHost(answer(s), answer(s)),
      answeredHost({ questionId: 'q1' }),
      answeredHost(answer(selection(['Unknown']))),
    ]
  ) await host(q, outcome);
  await host(wizard, answeredHost(answer(s)));
  await host(simple, null, [], 'during');
  await host(simple, null, [], 'before');
  await host(simple, null, [], undefined, 'host error');
  await host({}, null);
  await host(simple, answeredHost(answer(written('too late'))), [], 'immediate');

  const uiCases = [];
  async function ui(input, outcome, abort, large = false) {
    const controller = new AbortController();
    const calls = [];
    let tool;
    extension({
      registerCapability() {},
      registerTool: (t) => tool = t,
      ui: {
        request: async (form, opts) => {
          const { signal, ...options } = opts;
          if (signal !== controller.signal) throw Error('different signal');
          calls.push({ form, options });
          if (abort === 'during') controller.abort();
          return outcome;
        },
      },
    });
    if (abort === 'before') controller.abort();
    const result = await tool.execute('call', input, controller.signal, undefined, {
      sessionManager: { getSessionId: () => 'session-1' },
    });
    if (large) return { input, outcome, calls, result };
    uiCases.push({ input, outcome, abort, calls: calls.map((c) => c.options), result });
  }
  await ui({
    ...simple,
    context: 'Explain the tradeoff.',
    timeout: 1200,
    displayMode: 'overlay',
    singleSelectLayout: 'list',
  }, answered({ 'q1.text': 'A written answer' }));
  await ui(inputs[4], { state: 'cancelled', reason: 'unsupported' });
  await ui(wizard, answered(data.encodeAskUserFormAnswer(w.form, wizardAnswers).values));
  for (const allowMultiple of [false, true]) {
    await ui(
      { ...q, allowMultiple, allowFreeform: false },
      answered({ 'q1.selection': allowMultiple ? ['option2'] : 'option2' }),
    );
  }
  const pick = { ...q, allowMultiple: true },
    mode = 'q1.mode',
    sel = 'q1.selection',
    txt = 'q1.text',
    comment = 'q1.comment';
  for (
    const values of [
      {},
      { [mode]: 'selection' },
      ...[[], ['option1', 'option1'], ['option3'], ['option1', 'option2', 'option3']].map((ids) => ({
        [mode]: 'selection',
        [sel]: ids,
      })),
      { [mode]: 'selection', [sel]: ['option1'], [txt]: 'Conflicting answer' },
      ...['', '   '].map((t) => ({ [mode]: 'freeform', [txt]: t })),
      ...[{ [sel]: ['option1'] }, { [comment]: 'Comment on no selection' }, { unknown: true }, {
        [sel]: [],
        [comment]: '',
      }].map((m) => ({ [mode]: 'freeform', [txt]: 'Other', ...m })),
      { [mode]: 'skip' },
    ]
  ) await ui(pick, answered(values));
  for (const values of [{ [sel]: ['option1', 'option2'] }, { [sel]: 'option1', [comment]: 'Not allowed' }]) {
    await ui({ ...q, allowComment: false, allowFreeform: false }, answered(values));
  }
  for (
    const values of [{ [mode]: 'skip', 'q2.mode': 'skip' }, {
      [mode]: 'skip',
      [sel]: 'option1',
      'q2.mode': 'freeform',
      'q2.text': 'Answer',
    }]
  ) await ui({ questions: [q, simple] }, answered(values));
  await ui(q, { state: 'deferred', interactionId: 'interaction-42' });
  for (const reason of ['user', 'timeout', 'abort', 'unsupported', 'drain', 'restart', 'invented']) {
    await ui(q, { state: 'cancelled', reason });
  }
  for (
    const a of [envelope({}, 'cancel'), { ...envelope({ 'q1.text': 'Guess' }), actionId: 'invented' }, {
      ...envelope({}, 'cancel'),
      actionId: 'submit',
    }, envelope({ 'q1.text': 'No' }, 'cancel')]
  ) await ui(q, { state: 'answered', answer: a });
  await ui(q, { state: 'deferred', interactionId: '' });
  await ui(q, { state: 'invented' });
  for (const abort of ['before', 'during']) {
    await ui(q, answered({ [mode]: 'selection', [sel]: 'option1' }), abort);
  }
  const large = async () => {
    const cases = [];
    const run = async (i, o) => cases.push(await ui(i, o, undefined, true));
    await run({
      question: 'What about <b>literal</b> & `code`?',
      header: '## Scope',
      context: `Context ${
        'evidence '.repeat(1000)
      } <script>alert(1)</script> [unsafe](javascript:alert)\n[label]: file:///secret\n\u001b[31m`,
    }, answered({ [txt]: 'A written answer' }));
    await run({
      question: 'q'.repeat(100 * 1024),
      options: Array.from({ length: 100 }, (_, i) => i === 99 ? '🙂'.repeat(300) : `Choice ${i}`),
      allowFreeform: false,
    }, answered({ [sel]: 'option100' }));
    await run({ question: 'q'.repeat(128 * 1024) }, answered({ [txt]: 'A written answer' }));
    for (const text of ['😀'.repeat(8193), 'x'.repeat(32769)]) {
      await run(q, answered({ [mode]: 'freeform', [txt]: text }));
    }
    return cases;
  };
  return { fixture: { normalization, options, forms, hostCases, uiCases }, large };
}
