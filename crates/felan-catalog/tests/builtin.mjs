import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ai, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async dir => {
  const { builtinProviders } = await import(new URL('providers/all.js', ai));
  const { clampThinkingLevel, getSupportedThinkingLevels } = await import(new URL('models.js', ai));
  const { findEnvKeys, getEnvApiKey } = await import(new URL('env-api-keys.js', ai));
  const { MODEL_THINKING_LEVELS } = await import(new URL('providers/model-schema.js', ai));
  const providers = builtinProviders();
  const thinking = providers.flatMap(p => p.getModels().map(m => ({
    provider: p.id, id: m.id, levels: getSupportedThinkingLevels(m),
    clamped: [...MODEL_THINKING_LEVELS, 'unknown'].map(level => clampThinkingLevel(m, level)),
  })));
  const environment = [];
  function check(provider, env, adcExists = false) {
    environment.push({ provider, env, adcExists, keys: findEnvKeys(provider, env) ?? [], key: getEnvApiKey(provider, env) ?? null });
  }
  for (const p of providers) {
    check(p.id, {});
    const names = findEnvKeys(p.id, new Proxy({}, { get: (_, key) => key })) ?? [];
    for (const name of names) check(p.id, { [name]: `fixture-${name}` });
    check(p.id, Object.fromEntries(names.map(name => [name, `fixture-${name}`])));
  }
  for (const name of ['AWS_PROFILE', 'AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'AWS_BEARER_TOKEN_BEDROCK', 'AWS_CONTAINER_CREDENTIALS_RELATIVE_URI', 'AWS_CONTAINER_CREDENTIALS_FULL_URI', 'AWS_WEB_IDENTITY_TOKEN_FILE']) {
    check('amazon-bedrock', { [name]: 'fixture' });
  }
  check('amazon-bedrock', { AWS_ACCESS_KEY_ID: 'fixture', AWS_SECRET_ACCESS_KEY: 'test-secret' });
  await writeFile(join(dir, 'adc'), '{}');
  for (const present of [false, true]) {
    for (const project of [{}, { GOOGLE_CLOUD_PROJECT: 'p' }, { GCLOUD_PROJECT: 'p' }]) {
      for (const location of ['', 'region']) {
        check('google-vertex', { GOOGLE_APPLICATION_CREDENTIALS: join(dir, present ? 'adc' : 'absent'), ...project, GOOGLE_CLOUD_LOCATION: location }, present);
      }
    }
  }
  const account = [];
  for (const p of providers.filter(p => p.filterAllModels)) {
    const models = p.getAllModels();
    const chat = models.find(m => m.type === 'chat').id;
    const classifier = models.find(m => m.type === 'classifier').id;
    for (const credential of [null, { type: 'api_key' }, { type: 'oauth' },
      { type: 'oauth', availableModelIds: [] }, { type: 'oauth', availableModelIds: [null] },
      { type: 'oauth', availableModelIds: [chat], availableClassifierModelIds: [classifier] }]) {
      account.push({ provider: p.id, credential, allowed: p.filterAllModels(models, credential).map(m => [m.type, m.id]) });
    }
  }
  process.stdout.write(JSON.stringify({ thinking, environment, account }));
});
