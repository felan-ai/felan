import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';

const here = new URL('./', import.meta.url);
const dist = new URL('../../../original/apps/felan/dist/', here);
const references = new URL('../../../migration/session-cases/', here);
const load = path => import(new URL(`${path}.js`, dist));
const { createTerminalPresenters } = await load('tui/presenters');
const { ClientInteractionPresenters } = await load('client/presenters');
const { UiHintRenderers } = await load('client/hint-renderers');
const { ClientThemes } = await load('tui/theme-config');
const { createElementNavigation } = await load('tui/renderers/navigation');
const rows = [];
Date.now = () => 0;

const controller = { client: {}, subscribe: () => () => {} };
const terminal = createTerminalPresenters(controller, {}, {});
const generatedHints = ['ask-user.wizard/2', 'prewalk.plan-review/1', 'felan.context-report/1', 'felan.memory-history/1',
  'felan.insights-report/2', 'felan.savings-dashboard/1', 'fusion.model-picker/1', 'fusion.review/1', 'felan.tasks/1',
  'felan.processes/1', 'felan.prompt-history/1', 'felan.prompt-history/2', 'shell.execution/1.0.0', 'felan.powerline/3.0.0'];
for (const name of generatedHints) {
  const [id, version] = name.split('/');
  const hint = { id, version };
  rows.push({ name, kind: 'hint-route', input: { hint }, expected: Boolean(terminal.presenters.hints.get(hint)) });
}
await terminal.dispose();
const realHints = readFileSync(new URL('hints.jsonl', here), 'utf8').trim().split('\n').map(JSON.parse);
const hints = new UiHintRenderers();
for (const { name, hint } of realHints) {
  const controller = new AbortController();
  const original = { id: 'one', hint, revision: 1 };
  const next = { ...original, revision: 2 };
  const renderer = { updatePresentation: () => true };
  const remove = hints.register(hint, renderer);
  let duplicate;
  try { hints.register(hint, {}); } catch (error) { duplicate = error.message; }
  const before = hints.currentPresentation(original, controller.signal).revision;
  const registered = hints.get(hint) === renderer;
  const updated = hints.updatePresentation(next, controller.signal);
  const after = hints.currentPresentation(original, controller.signal).revision;
  controller.abort();
  const aborted = hints.updatePresentation(original, controller.signal);
  remove();
  const removed = hints.get(hint) === undefined;
  rows.push({ name, kind: 'hint-registry', input: { hint, original, next }, expected: { duplicate, before, registered, updated, after, aborted, removed } });
}

const interactions = new Map();
const keep = item => {
  if (!item || !['waiting', 'deferred'].includes(item.state) || item.request.multiple) return;
  const key = item.request.kind;
  if (!interactions.has(key)) interactions.set(key, item);
};
for (const track of readdirSync(references).filter(name => /^reference(?:-|$)/.test(name)).sort()) for (const scenario of readdirSync(new URL(`${track}/`, references)).sort()) {
  const file = new URL(`${track}/${scenario}/server-frames.jsonl`, references);
  if (!existsSync(file)) continue;
  for (const line of readFileSync(file, 'utf8').trim().split('\n')) {
    if (!line) continue;
    const { frame } = JSON.parse(line);
    if (frame.change?.type === 'interaction.requested') keep(frame.change.interaction);
    for (const item of frame.result?.snapshot?.interactions ?? []) keep(item);
  }
}
const realInteractions = interactions.size;
const choices = [{ id: 'one', title: 'First', description: 'Example description' }, { id: 'two', title: 'Second' }];
const generated = [
  { kind: 'select', title: 'Pick', choices, multiple: false }, { kind: 'confirm', title: 'Confirm', message: 'Continue?' },
  { kind: 'input', title: 'Input', placeholder: 'Placeholder', initialValue: 'initial' }, { kind: 'editor', title: 'Edit', initialValue: 'initial' },
  { kind: 'tool_approval', toolCallId: 'call', toolName: 'read', summary: 'Read one file?', options: choices },
  { kind: 'dependency', dependency: 'example', message: 'Install this dependency?' },
];
for (const request of generated) interactions.set(request.kind, { id: 'interaction', state: 'waiting', scope: { kind: 'host' }, request, createdAt: 0, expiresAt: 100 });
for (const [kind, interaction] of interactions) {
  const seen = [];
  const ui = {
    select(title, labels) { seen.push(['select', title, labels]); return labels[0]; },
    confirm(title, message) { seen.push(['confirm', title, message]); return true; },
    editor(title, initial) { seen.push(['editor', title, initial]); return 'example'; },
    input(title, placeholder, options) { seen.push(['input', title, placeholder ?? null, options.initialValue ?? null]); return 'example'; },
  };
  const presenter = new ClientInteractionPresenters(ui);
  if (kind === 'form') presenter.hints.register(interaction.request.form.hint, { form(form) {
    seen.push(['form', form]);
    const cancel = form.actions.find(action => action.outcome === 'cancel');
    return { kind: 'form', actionId: cancel.id, outcome: cancel.outcome, values: {} };
  } });
  const result = await presenter.present(interaction, new AbortController().signal);
  rows.push({ name: kind, kind: 'interaction', input: { interaction, now: 0 }, expected: { seen, result } });
  if (kind === 'select') {
    Date.now = () => 100;
    rows.push({ name: `${kind}/expired`, kind: 'interaction', input: { interaction, now: 100 }, expected: { seen: [], result: await presenter.present(interaction, new AbortController().signal) } });
    Date.now = () => 0;
  }
  const controller = new AbortController();
  controller.abort();
  rows.push({ name: `${kind}/aborted`, kind: 'interaction', input: { interaction, now: 0, aborted: true }, expected: { seen: [], result: await presenter.present(interaction, controller.signal) } });
}
for (const override of [undefined, 'felan-light/felan-dark', 'missing']) {
  const config = new ClientThemes(undefined, override, 'light');
  await config.load();
  const values = [];
  const state = () => ({ value: config.value, names: config.names, theme: config.theme.name, warnings: config.warnings });
  values.push(state());
  for (const step of ['dark', 'preview', 'drop', 'update', 'invalid']) {
    try {
      if (step === 'dark') config.setAppearance('dark');
      if (step === 'preview') config.preview('light');
      if (step === 'drop') config.preview(undefined);
      if (step === 'update') await config.update('felan-light');
      if (step === 'invalid') config.preview('missing');
      values.push(state());
    } catch (error) { values.push(error.message); }
  }
  rows.push({ name: override ?? 'default', kind: 'theme-config', input: { override }, expected: values });
}
const navigation = createElementNavigation();
for (let index = 0; index < 130; ++index) navigation.set(`row-${index}`, index);
navigation.set('row-2', 20);
navigation.delete('row-5');
navigation.set('next', 130);
rows.push({ name: 'navigation', kind: 'navigation', input: { count: 130 }, expected: ['row-0', 'row-1', 'row-2', 'row-3', 'row-5', 'next'].map(id => [id, navigation.has(id), navigation.get(id) ?? null]) });
writeFileSync(new URL('presenters.jsonl', here), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
console.log(`Recorded ${rows.length} presenter, hint and theme catalog cases. ${realInteractions} interaction kinds came from the session recordings.`);
