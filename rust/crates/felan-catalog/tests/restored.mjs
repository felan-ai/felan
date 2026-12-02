import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { builtinProviders, getBuiltinModelDataGeneratedAt } = await import(new URL('providers/all.js', ai));
  const { withRemoteCatalog, withPersonalizedCatalog } = await import(new URL('remote-catalog-provider.js', core));
  const generatedAt = getBuiltinModelDataGeneratedAt();
  const cases = [];
  for (const id of ['deepseek', 'radius', 'openrouter']) {
    const base = builtinProviders().find(p => p.id === id);
    const [first, second] = base.getModels();
    const models = [{ ...second, name: 'cached' }, { ...first, type: 'classifier', name: 'classifier' }, { ...first, id: 'legacy-chat', type: undefined }, { ...first, provider: 'unrelated' }];
    for (const stored of [null, { models: [] }, { models }, ...[-1, 0, 1].map(delta => ({ models, lastModified: generatedAt + delta }))]) {
      const p = id === 'deepseek' ? withRemoteCatalog(base, undefined, generatedAt)
        : id === 'openrouter' ? withPersonalizedCatalog(base, () => { throw Error('unexpected network refresh'); }, undefined, generatedAt) : base;
      await p.refreshModels({ allowNetwork: false, signal: new AbortController().signal, stored,
        publish: ({ update }) => { update?.(); return true; } });
      cases.push({ id, stored, expected: p.getAllModels().map(m => [m.type, m.id, m.name]) });
    }
  }
  process.stdout.write(JSON.stringify(cases));
});
