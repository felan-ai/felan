export function expiryCases(register, { at, model, assistant, warm }) {
  const event = (event) => ({ event });
  const tick = (tick) => ({ tick });
  const take = { take: true };
  const start = event('session_start');
  const cases = [];
  const add = (name, steps, input = {}) => cases.push({ name, steps, model: model({ short: 60 }), initial: [assistant()], ...input });
  add('unknown lifetime', [start, tick(60_000), take], { model: model() });
  add('missing cache', [start], { initial: [] });
  add('disabled configuration has no hooks', [start, tick(40_000), take], { enabled: false });
  add('idle session in lead window', [start, take, tick(39_999), take, tick(1), take, take, { finish: 'success' }, take]);
  add('inside lead window', [start, tick(0), take, { finish: 'success' }, take], { initialTime: 55_000 });
  for (const hook of ['session_start', 'agent_settled', 'session_tree', 'model_select', 'agent_start', 'session_compact', 'session_shutdown', 'session_before_switch', 'session_before_fork']) {
    add(`timer replacement on ${hook}`, [start, tick(10_000), event(hook), tick(30_000), take]);
  }
  for (const [name, patch] of Object.entries({
    'auto-compaction-disabled': { auto: false }, 'agent-busy': { idle: false }, 'pending-messages': { pending: true },
    'context-usage-unavailable': { tokens: null }, 'context-too-small': { tokens: 29_999 }, 'model-unavailable': { eligible: false },
  })) {
    add(name, [start, { patch }, tick(40_000), take, tick(60_000)], { eligible: patch.eligible });
  }
  add('warmer moves expiry', [start, { entries: [assistant(), warm(30_000)] }, tick(40_000), take, tick(30_000), take]);
  add('cache clears before firing', [start, { entries: [] }, tick(40_000), take]);
  add('expired before scheduling', [start, take], { initialTime: 60_000 });
  add('expires before firing', [start, { jump: 20_000 }, tick(40_000), take]);
  add('completion clears unconsumed trigger', [start, tick(40_000), { finish: 'success' }, take]);
  add('cancellation clears unconsumed trigger', [start, tick(40_000), { finish: 'cancelled' }, take]);
  add('failure clears unconsumed trigger', [start, tick(40_000), { finish: 'provider failed' }, take]);
  add('does not overlap consumed attempt', [start, tick(40_000), take, event('agent_settled'), tick(1_000), take]);
  add('stale callback cannot clear next attempt', [start, tick(40_000), event('session_before_switch'), take,
    start, tick(0), { finish: 'old failure' }, take, take, { finish: 'success' }]);

  for (const input of cases) {
    let elapsed = input.initialTime ?? 0;
    let offset = 0;
    let entries = input.initial;
    let settings = { auto: true, idle: true, pending: false, tokens: 30_000, eligible: true };
    const handlers = new Map();
    const timers = new Map();
    const active = [];
    let nextTimer = 0;
    const observed = { logs: [], notifications: [], starts: 0, takes: [] };
    const sessionId = 'session-1';
    const ctx = {
      model: input.model,
      sessionManager: { getBranch: () => entries, getSessionId: () => sessionId },
      ui: { notify: (message, level) => { observed.notifications.push([message, level]); } },
      isIdle: () => settings.idle,
      hasPendingMessages: () => settings.pending,
      getContextUsage: () => ({ tokens: settings.tokens }),
      compact: (options) => { observed.starts++; active.push(options); },
    };
    const scheduler = register({
      on: (name, handler) => { handlers.set(name, handler); },
      getSettings: () => ({ compaction: { enabled: settings.auto } }),
      runtime: { logger: { child: (fields) => ({ debug: (data, message) => {
        observed.logs.push({ level: 'debug', fields: { ...fields, ...data }, message });
      } }) } },
    }, {
      enabled: input.enabled ?? true,
      minContextTokens: 30_000,
      canCompact: () => settings.eligible ? { ok: true } : { ok: false, reason: 'model-unavailable' },
      now: () => at + elapsed + offset,
      setTimer(fn, ms) { const id = ++nextTimer; timers.set(id, { fn, at: elapsed + ms }); return id; },
      clearTimer(id) { timers.delete(id); },
    });
    for (const step of input.steps) {
      if (step.event) handlers.get(step.event)?.({}, ctx);
      if (step.patch) settings = { ...settings, ...step.patch };
      if (step.entries) entries = step.entries;
      if (step.jump) offset += step.jump;
      if (step.take) observed.takes.push(scheduler.takeTrigger());
      if (step.finish) {
        const options = active.shift();
        if (step.finish === 'success') options.onComplete();
        else options.onError(new Error(step.finish));
      }
      if (step.tick !== undefined) {
        elapsed += step.tick;
        for (const [id, timer] of [...timers]) {
          if (elapsed < timer.at) continue;
          timers.delete(id);
          timer.fn();
        }
      }
    }
    input.expected = observed;
  }
  return cases;
}
