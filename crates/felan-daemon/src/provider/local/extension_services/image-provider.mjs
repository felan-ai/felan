import { writeFile } from 'node:fs/promises';
import { ai, core, inReferenceEnvironment } from '../../../../../felan-catalog/scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { ModelRuntime } = await import(new URL('model-runtime.js', core));
  const { AuthStorage } = await import(new URL('auth-storage.js', core));
  const { builtinProviders } = await import(new URL('providers/all.js', ai));
  const { createLocalModelsService } = await import('../../../../../../original/apps/felan/dist/providers/models.js');
  const providers = builtinProviders();
  const original = providers.find(p => p.id === 'openrouter').getAllModels().find(m => m.type === 'image');
  const seed = [original, { ...original, provider: 'unrelated', id: 'other-image' }];
  const image = { ...original, id: 'fixture-image' };
  const chat = providers.find(p => p.id === 'openrouter').getModels()[0];
  const refs = [...seed, image].map(({ provider, id }) => ({ provider, id }));
  const cases = [];
  for (const [kind, configured, images] of [['baseline', true, []], ['config', true, []], ['native', true, []], ['native', false, []], ['native', true, [image]], ['native', false, [image]]]) {
    const credentials = AuthStorage.inMemory({ openrouter: { type: 'api_key', key: 'synthetic-key' } });
    const runtime = await ModelRuntime.create({ credentials, modelsPath: null });
    runtime.registerNativeProvider({ id: 'unrelated', getModels: () => [], getAllModels: () => [seed[1]],
      auth: { apiKey: { check: async () => ({ type: 'api_key', source: 'fixture' }) } } });
    if (kind === 'config') {
      runtime.registerProvider('openrouter', { models: [chat], apiKey: 'synthetic-key' });
    } else if (kind === 'native') {
      runtime.registerNativeProvider({ id: 'openrouter', getModels: () => [chat], getAllModels: () => [chat, ...images],
        auth: { apiKey: { check: async () => configured ? { type: 'api_key', source: 'fixture' } : undefined,
          resolve: async () => configured ? { auth: { apiKey: 'synthetic-key' }, source: 'fixture' } : undefined } } });
    }
    const service = createLocalModelsService({ modelRuntime: runtime, sessionId: 'fixture', getAllowedModels: () => refs });
    const list = async provider => (await service.getAvailableOfType('image', provider)).map(({provider, id}) => ({provider, id}));
    cases.push({ kind, configured, images, all: await list(), filtered: await list('openrouter') });
  }
  const text = JSON.stringify({ seed, cases }, null, 2) + '\n';
  if (process.argv.includes('--write')) {
    await writeFile(new URL('image-provider.json', import.meta.url), text, { flag: 'wx' });
  } else {
    process.stdout.write(text);
  }
});
