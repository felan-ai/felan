import { createLocalBrowserAuthorizationHost } from '../../../../original/apps/felan/dist/providers/browser/authorization-host.js';
import { createBrowserAuthorizationPresentation } from '../../../../original/apps/felan/dist/providers/ui/extension-ui.js';

const origin = 'https://example.com';
const reason = 'Read the account report.';
const applicationPath = '/Applications/Google Chrome.app';
const connection = { port: 4141, webSocketPath: '/devtools/browser' };
const proxy = { port: 4242, webSocketPath: '/felan-browser/fake' };
const disabled = { state: 'disabled', processId: 123, applicationPath };
const ready = { state: 'ready', processId: 123, connection };
const unavailable = { state: 'unavailable', reason: 'Enabled but unavailable.' };

async function run(options) {
  const controller = new AbortController();
  const leaseController = new AbortController();
  const events = [];
  const step = (name) => {
    events.push(name);
    if (options.cancel === name) controller.abort();
    if (options.fail === name) throw new Error('private fixture error');
  };
  const lease = {
    connection: proxy,
    connected: !options.disconnected,
    signal: leaseController.signal,
    async close() { step('close'); leaseController.abort(); },
  };
  if (options.terminated) leaseController.abort();
  if (options.cancel === 'before') controller.abort();
  let inspections = 0;
  const host = createLocalBrowserAuthorizationHost({
    runtime: { kind: options.local === false ? 'docker' : 'host' },
    authorizationPolicy: options.policy ?? 'ask',
    presentation: () => options.presentation === false ? undefined : {
      async consent() { step('consent'); return options.choice === 'deny' ? undefined : (options.choice ?? 'once'); },
      async openSetup() { step('open'); if (options.setup === false) return false; step('opener'); return true; },
      async ready() { step('ready'); return options.ready !== false; },
    },
    async inspect() {
      step(`inspect${++inspections}`);
      if (inspections === 1 && options.disabled) return disabled;
      if (options.unavailable) return unavailable;
      if (options.stillDisabled) return disabled;
      return options.replaced ? { ...ready, processId: 456 } : ready;
    },
    async createLease() { step('lease'); return lease; },
    async persistAuthorizationPolicy() { step('persist'); },
  });
  const request = {
    origin, reason, signal: controller.signal,
    extensionContext: { ui: {
      setStatus(_key, text) { step(text === undefined ? 'clear' : text); },
      notify(text, severity) { step(`${severity}: ${text}`); },
    } },
    async attach(_connection, _lease) {
      if (_connection !== proxy || _lease !== lease) throw new Error('not the fake lease');
      step('attach');
      return { ready: !options.rejected, reason: options.attachReason };
    },
  };
  let outcome;
  try { outcome = await host.authorize(request); }
  catch (error) { outcome = { error: error.message }; }
  return { outcome, events };
}

const cases = {
  once: {},
  always: { choice: 'always' },
  policy: { policy: 'always-allow' },
  deny: { choice: 'deny' },
  persistFailed: { choice: 'always', fail: 'persist' },
  enabledAfterSetup: { disabled: true },
  setupDeclined: { disabled: true, setup: false },
  readyDeclined: { disabled: true, ready: false },
  stillDisabled: { disabled: true, stillDisabled: true },
  replaced: { disabled: true, replaced: true },
  unavailable: { unavailable: true },
  unavailableAfterSetup: { disabled: true, unavailable: true },
  noPresentation: { presentation: false },
  nonLocal: { local: false },
  rejected: { rejected: true },
  rejectedWithReason: { rejected: true, attachReason: 'Fake Chrome rejected this connection.' },
  disconnected: { disconnected: true },
  terminated: { terminated: true },
  cancelBefore: { cancel: 'before' },
  cancelConsent: { cancel: 'consent' },
  cancelPersist: { choice: 'always', cancel: 'persist' },
  cancelInspect: { cancel: 'inspect1' },
  cancelOpen: { disabled: true, cancel: 'open' },
  cancelOpener: { disabled: true, cancel: 'opener' },
  cancelReady: { disabled: true, cancel: 'ready' },
  cancelReinspect: { disabled: true, cancel: 'inspect2' },
  cancelLease: { cancel: 'lease' },
  cancelAttach: { cancel: 'attach' },
  cancelClose: { rejected: true, cancel: 'close' },
  cleanupFailed: { rejected: true, fail: 'close' },
  clearFailed: { rejected: true, fail: 'clear' },
  privateException: { fail: 'lease' },
};

const forms = [];
const answers = ['once', 'always', 'deny', 'open', 'continue', 'cancel'];
const port = {
  canPresent(_request, audience) { return audience === 'owner'; },
  subscribeClients() { return () => {}; },
  async request(request, { audience }) {
    const actionId = answers.shift();
    forms.push({ audience, ...request });
    return { state: 'answered', answer: { kind: 'form', outcome: ['deny', 'cancel'].includes(actionId) ? 'cancel' : 'submit', actionId } };
  },
};
const presentation = createBrowserAuthorizationPresentation({
  port,
  async openBrowserSetup(path) { if (path !== applicationPath) throw new Error('not the fake application path'); },
})();
const signal = new AbortController().signal;
const choices = [
  await presentation.consent(origin, reason, signal),
  await presentation.consent(origin, undefined, signal),
  await presentation.consent(origin, reason, signal),
  await presentation.openSetup(applicationPath, signal),
  await presentation.ready(signal),
  await presentation.ready(signal),
];
const results = Object.fromEntries(await Promise.all(Object.entries(cases).map(async ([name, options]) => [name, { options, ...await run(options) }])));
const rows = Object.entries(results).map(([name, value]) => `    ${JSON.stringify(name)}: ${JSON.stringify(value)}`);
const formRows = forms.map(form => `      ${JSON.stringify(form)}`);
console.log(`{
  "cases": {
${rows.join(',\n')}
  },
  "presentation": {
    "forms": [
${formRows.join(',\n')}
    ],
    "choices": ${JSON.stringify(choices)}
  }
}`);
