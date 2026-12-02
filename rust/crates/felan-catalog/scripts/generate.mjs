import { readFile, writeFile } from 'node:fs/promises';
import { ai, core, inReferenceEnvironment } from './reference.mjs';

await inReferenceEnvironment(async () => {
  const { builtinProviders, getBuiltinModelDataGeneratedAt } = await import(new URL('providers/all.js', ai));
  const { findEnvKeys } = await import(new URL('env-api-keys.js', ai));
  const { defaultModelPerProvider } = await import(new URL('model-resolver.js', core));
  const { ModelsConfigSchema } = await import(new URL('model-config.js', core));
  const modelSchema = await import(new URL('providers/model-schema.js', ai));
  const version = async url => JSON.parse(await readFile(url, 'utf8')).version;
  const present = new Proxy({}, { get: (_, name) => name });
  const providers = builtinProviders().map(provider => ({
    definition: provider,
    envKeys: findEnvKeys(provider.id, present) ?? [],
    models: provider.getAllModels(),
  }));
  const catalog = {
    piAi: await version(new URL('../package.json', ai)),
    piCodingAgent: await version(new URL('../../package.json', core)),
    generatedAt: getBuiltinModelDataGeneratedAt(),
    defaultModels: defaultModelPerProvider,
    modelSchema,
    modelsConfigSchema: ModelsConfigSchema,
    providers,
  };
  const json = JSON.stringify(catalog, null, 2) + '\n';
  if (process.argv[2] === '--write') {
    await writeFile(new URL('../data/catalog.json', import.meta.url), json);
  } else {
    process.stdout.write(json);
  }
});
