import { createExtensionRuntime, loadExtensionFromFactory } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/loader.js';
import { createEventBus } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/event-bus.js';

export async function namespaces(cwd) {
  const runtime = createExtensionRuntime(), bus = createEventBus();
  const apis = [];
  for (const name of ['producer', 'reader']) {
    await loadExtensionFromFactory(pi => { apis.push(pi); }, cwd, bus, runtime, name);
  }
  const [producer, reader] = apis;
  const names = () => reader.getPendingNamespaces().map(({ namespace }) => namespace);
  const outcome = entry => entry.ready.then(() => 'ready', error => error.message);
  const cases = { empty: names() };
  const old = Promise.withResolvers(), replacement = Promise.withResolvers(), unrelated = Promise.withResolvers();
  producer.registerPendingNamespace({ name:'docs', aliases:['old'] }, old.promise);
  producer.registerPendingNamespace({ name:'tools' }, unrelated.promise);
  const [oldEntry, unrelatedEntry] = reader.getPendingNamespaces();
  cases.declared = names();
  reader.registerPendingNamespace({ name:'docs', aliases:['new'], description:'Docs', instructions:'Read first.' }, replacement.promise);
  const [newEntry] = producer.getPendingNamespaces();
  cases.replaced = names();
  old.resolve();
  cases.oldWaiter = await outcome(oldEntry);
  cases.afterOld = names();
  const cancel = new AbortController();
  const cancelled = new Promise(resolve => cancel.signal.addEventListener('abort', () => resolve('cancelled'), { once:true }));
  const wait = Promise.race([outcome(newEntry), cancelled]);
  cancel.abort();
  cases.cancelledWaiter = await wait;
  cases.timedOutWaiter = await Promise.race([outcome(newEntry), new Promise(resolve => setTimeout(() => resolve('timeout'), 0))]);
  cases.afterCancelledWaits = names();
  unrelated.resolve();
  cases.unrelatedWaiter = await outcome(unrelatedEntry);
  cases.afterUnrelated = names();
  replacement.reject(new Error('Fixture connection failed'));
  cases.rejectedWaiter = await outcome(newEntry);
  cases.afterRejected = names();
  return cases;
}
