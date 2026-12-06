import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { builtinProviders, getBuiltinModelDataGeneratedAt } = await import(new URL('providers/all.js', ai));
  const { withRemoteCatalog, withPersonalizedCatalog } = await import(new URL('remote-catalog-provider.js', core));
  const generatedAt = getBuiltinModelDataGeneratedAt();
  const cases = [];
  const record = async (id, provider, stored, name) => {
    await provider.refreshModels({ allowNetwork: false, signal: new AbortController().signal, stored,
      publish: ({ update }) => { update?.(); return true; } });
    cases.push({ id, name, stored, expected: provider.getAllModels().map(m => [m.type, m.id, m.name, m.api]) });
  };
  for (const id of ['deepseek', 'radius', 'openrouter']) {
    const base = builtinProviders().find(p => p.id === id);
    const [first, second] = base.getModels();
    const models = [{ ...second, name: 'cached' }, { ...first, type: 'classifier', name: 'classifier' }, { ...first, id: 'legacy-chat', type: undefined }, { ...first, provider: 'unrelated' }];
    for (const stored of [null, { models: [] }, { models }, ...[-1, 0, 1].map(delta => ({ models, lastModified: generatedAt + delta }))]) {
      const p = id === 'deepseek' ? withRemoteCatalog(base, undefined, generatedAt)
        : id === 'openrouter' ? withPersonalizedCatalog(base, () => { throw Error('unexpected network refresh'); }, undefined, generatedAt) : base;
      await record(id, p, stored, id);
    }
  }
  const openrouter = builtinProviders().find(p => p.id === 'openrouter');
  const image = api => openrouter.getAllModels().find(m => m.type === 'image' && m.api === api);
  const old = { ...image('openrouter-chat-images'), api: 'openrouter-images' };
  const direct = image('openrouter-images');
  const chat = image('openrouter-chat-images');
  for (const [name, models] of [
    ['legacy OpenRouter images', [old, { ...chat, provider: 'unrelated' }]],
    ['mixed OpenRouter image APIs', [direct, chat]],
    ['only the new OpenRouter chat image API', [chat]],
  ]) {
    const p = withPersonalizedCatalog(openrouter, () => { throw Error('unexpected network refresh'); }, undefined, generatedAt);
    await record('openrouter', p, { models }, name);
  }
  process.stdout.write(JSON.stringify(cases));
});
