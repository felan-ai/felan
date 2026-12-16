import assert from 'node:assert/strict';
import { setTimeout as sleep } from 'node:timers/promises';
import { InteractionBroker } from '../../../../original/apps/daemon/dist/daemon/broker.js';
import { prepareHostInteraction } from '../../../../original/apps/daemon/dist/setup/open.js';
import { prepareLocalInteractionOpen } from '../../../../original/apps/felan/dist/providers/setup-open.js';

const store = {
  owner: { assertCurrent() {} }, snapshot: () => ({ clock: 0 }), interactions: () => [],
  putInteraction() { throw new Error('Transient form reached the store'); },
};
let now = 100;
const frames = [];
const broker = new InteractionBroker({ store, ownerPrincipal: 'local', now: () => now, publish(item, revisions) {
  assert.deepEqual(revisions, {});
  if (!broker.canReceive('console', item)) return;
  const { id, createdAt, expiresAt, resolvedAt, ...rest } = item;
  frames.push({ v: 1, interaction: { ...rest,
    ...(expiresAt === undefined ? {} : { timeout: expiresAt - createdAt }),
    ...(resolvedAt === undefined || expiresAt === undefined ? {} : { reachedDeadline: resolvedAt >= expiresAt }),
  } });
} });
const console = { principal: 'local', kind: 'tui', attachment: 'console', interactionKinds: ['form'], sessions: [] };
const observer = { ...console, attachment: 'observer', interactionKinds: [] };
broker.connected(console);
broker.connected(observer);
const request = { kind: 'form', form: { title: 'Continue?', fallback: 'Continue?', input: { fields: [] },
  actions: [{ id: 'done', label: 'Done', target: 'element', outcome: 'submit' }] } };
const scope = { kind: 'host' };
const waiting = broker.request(request, scope, { transient: true });
const [item] = broker.pending();
const error = (action) => {
  try { action(); } catch (e) { return e.code ?? e.message; }
  throw new Error('Expected the action to fail');
};
const open = (id, client) => prepareHostInteraction({ broker,
  assertCurrent: () => {}, prepareOpen: (request, signal) => prepareLocalInteractionOpen({}, request, signal),
}, id, client, new AbortController().signal);
const opening = { ineligible: error(() => open(item.id, observer.attachment)),
  unsupported: error(() => open(item.id, console.attachment)) };
const answer = { kind: 'form', actionId: 'done', outcome: 'submit', values: {} };
const command = { request: { op: 'interaction.answer', params: { interactionId: item.id, answer } },
  assertDispatch() {}, dispatch(effect) { effect(); } };
const ineligible = error(() => broker.dispatch(command, observer));
broker.dispatch(command, console);
const answered = await waiting;
opening.resolved = error(() => open(item.id, console.attachment));
const expires = broker.request(request, scope, { transient: true, timeout: 100 });
now += 100;
const keepAlive = new AbortController();
const kept = sleep(5000, undefined, { signal: keepAlive.signal }).catch(e => {
  if (e.name !== 'AbortError') throw e;
});
const expired = await expires;
keepAlive.abort();
await kept;
const detaches = broker.request(request, scope, { transient: true });
broker.disconnected(console.attachment);
const detached = await detaches;
const result = { frames, opening, ineligible, answered, expired, detached };
assert.deepEqual(broker.pending(), []);
process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
