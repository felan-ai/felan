const response = (provider, id, api) => ({ provider, id, api });
const openai = id => response('openai', id, 'openai-responses');
const codex = id => response('openai-codex', id, 'openai-codex-responses');
const request = (model, payload, options, select) => ({ model, payload, options, select });
const reasoning = { effort: 'high' };
const responseModels = [codex('gpt-6.1-sol'), { ...codex('gpt-6.1-sol'), provider: 'openai' }, openai('gpt-6.1-sol')];
const priorities = ['normal', 'fast', 'ultrafast'];
export const priorityIds = ['gpt-6-astra', 'gpt-6.1-sol', 'gpt-6.2-astra', 'gpt-6.2-sol',
  'gpt-6.3-astra', 'gpt-6.3-sol', 'gpt-6.10-sol', 'gpt-7-astra', 'gpt-7-sol', 'gpt-10-astra',
  'gpt-6.0-astra', 'gpt-7.0-sol', 'gpt-6-sol', 'gpt-6.0-sol', 'gpt-5.99-astra',
  'gpt-6.2-astra-preview', 'gpt-6.2-sol-preview', 'gpt-6.3.1-astra', 'gpt-6.3-other',
  'gpt-06-astra', 'gpt-6.01-sol', 'gpt-0-astra', 'gpt-6.00-astra', 'GPT-6-astra',
  'gpt-6.-astra', 'gpt-6.١-sol', 'gpt-6-astra\n',
  `gpt-${'9'.repeat(400)}-sol`, `gpt-6.${'9'.repeat(400)}-sol`,
  'gpt-5.6-sol', 'gpt-unknown'];
const toolPayload = {
  tools: [
    { type: 'function', name: 'optional', strict: null, parameters: {} },
    { type: 'function', name: 'strict', strict: true, parameters: {} },
    { type: 'function', name: 'loose', strict: false, parameters: {} },
    { type: 'function', name: 'absent', parameters: {} },
    { type: 'custom', name: 'grammar', strict: null, format: { type: 'grammar' } },
    { type: 'web_search_preview', strict: null },
  ],
};
const payloadWithUpdate = {
  model: 'gpt-6.1-sol', reasoning: { effort: 'medium' },
  input: [
    { role: 'user', content: 'Continue' },
    { type: 'configuration_update', reasoning },
  ],
};
const ineligible = [
  response('custom', 'gpt-6-astra', 'openai-responses'), openai('o3'),
  response('openai', 'gpt-6-astra', 'openai-completions'),
  response('anthropic', 'gpt-5.4', 'openai-responses'),
];
const transports = [undefined, 'websocket', 'websocket-cached', 'sse', 'auto'];
const premium = { service_tier: 'ultrafast' };
const premiumOptions = { serviceTier: 'ultrafast', transport: 'sse' };
const cases = [
  ['tier after model select', { priority: 'ultrafast', fast: false },
    [...priorityIds, priorityIds[0]].map(id => request(codex(id), { model: id, reasoning }, undefined, true))],
  ['reasoning update', {}, responseModels.map(model => request(model, payloadWithUpdate))],
  ['premium tier preserved', {}, [request(codex('gpt-6-astra'), premium, premiumOptions)]],
  ['premium tier overridden', { priority: 'normal' }, [request(codex('gpt-6-astra'), premium, premiumOptions)]],
  ['verbosity merge', { fast: true, verbosity: 'medium' }, [request(openai('gpt-5.4'), { model: 'gpt-5.4', text: { format: { type: 'text' } } })]],
  ['strictness hook', {}, [request(codex('gpt-6-astra'), toolPayload)]],
  ['strictness', { verbosity: 'high' }, [openai('gpt-6-astra'), codex('gpt-6-astra')].map(model => request(model, toolPayload))],
  ['malformed and compatible tools', {}, [
    request(openai('gpt-5.4'), { tools: [{ type: 'function', name: 'tool', strict: false }] }),
    request(openai('gpt-5.4'), { tools: 'not-an-array' }),
  ]],
  ['ineligible payloads', { fast: true, verbosity: 'high' }, [
    ...ineligible.map(model => request(model, { untouched: true }, { transport: 'websocket' })),
    request(ineligible[3], toolPayload), request(openai('gpt-6-astra'), null),
    request(undefined, toolPayload),
  ]],
  ...priorities.map(priority => [`ineligible ${priority}`, { priority },
    ineligible.slice(0, 3).map(model => request(model, {}, { transport: 'sse' }))]),
  ['native fields', { fast: true, verbosity: 'high' }, [
    codex('gpt-5.3-codex'), openai('gpt-5.4'), response('custom', 'gpt-5.4', 'openai-responses'),
    response('openai-codex', 'gpt-5.3-codex', 'openai-completions'), codex('gpt-6-astra'),
  ].map(model => request(model, {}, { transport: 'websocket', sessionId: 'session-1' }))],
  ...[true, false].map(forceCachedWebSockets => [`transport cache ${forceCachedWebSockets}`, { forceCachedWebSockets },
    transports.map(transport => request(codex('gpt-5.3-codex'), {}, { transport }))]),
];

export async function collectRequests(pkg, recorder, record) {
  const choices = [{}, { fast: true }, ...priorities.flatMap(priority => [false, true].map(fast => ({ priority, fast })))];
  const priority = [];
  for (const overrides of choices) {
    const config = { ...pkg.DEFAULT_CODEX_CONFIG, ...overrides };
    for (const { provider, api } of responseModels) {
      const tiers = priorityIds.map(id => {
        const model = response(provider, id, api);
        const request = pkg.applyCodexRequestOptions({ model: id, reasoning }, { model }, config);
        const native = transport => pkg.resolveCodexStreamOptions(model, { transport }, config).serviceTier;
        return [request.service_tier, native('sse'), native('websocket')];
      });
      priority.push({ overrides, provider, api, tiers });
    }
  }
  const traces = [];
  for (const [name, overrides, inputs] of cases) {
    const h = recorder(overrides);
    await pkg.default(h.pi);
    const config = { ...pkg.DEFAULT_CODEX_CONFIG, ...overrides };
    const steps = [];
    for (const input of inputs) {
      const { model, payload, options, select } = input;
      if (select) await h.emit('model_select', { model }, { model });
      const output = await h.emit('before_provider_request', { payload }, { model });
      const native = model && pkg.resolveCodexStreamOptions(model, options, config);
      steps.push({ ...input, output, native });
    }
    traces.push({ name, overrides, steps });
  }
  const eligibility = [undefined, openai('gpt-5.4'), codex('gpt-5.3-codex'), codex('gpt-6-astra'),
    openai('o3'), codex('codex-mini'), response('custom', 'gpt-5.4', 'openai-responses'),
    response('OpenAI', 'gpt-5.4', 'openai-responses')]
    .map(model => ({ model, eligible: pkg.supportsCodexModel(model) }));
  await record('request.json', { priorityIds, priority, traces, eligibility });
}
