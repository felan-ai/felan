import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async dir => {
  const { ModelRuntime } = await import(new URL('model-runtime.js', core));
  const { AuthStorage } = await import(new URL('auth-storage.js', core));
  const { InMemoryCodingAgentModelsStore } = await import(new URL('models-store.js', core));
  const now = 1800000000000;
  // The original file lock reads its own wall clock. Fix only the persisted cache timestamp.
  const gateway = 'https://fixture.invalid';
  const config = { providers: { 'radius-alias': { oauth: 'radius', baseUrl: `${gateway}/v1` } } };
  const chat = { id: 'legacy', name: 'Legacy', input: ['text'], contextWindow: 12, maxTokens: 10, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, reasoning: false };
  const gatewayConfig = { baseUrl: `${gateway}/v1`, models: [null, chat, { id: 'ignored' }], decision: [chat], images: [{ ...chat, output: ['image'] }] };
  const oauth = { type: 'oauth', access: 'synthetic-access', refresh: 'synthetic-refresh', expires: now + 86400000 };
  const legacy = { ...oauth, gatewayConfig };
  const authPath = join(dir, 'agent', 'auth.json');
  const modelsPath = join(dir, 'agent', 'models.json');
  await writeFile(modelsPath, JSON.stringify(config));
  const cases = [];
  for (const [name, entries, stored, provider] of [
    ['imports only chat', { radius: legacy }, {}, 'radius'],
    ['alias receives own provider ID', { 'radius-alias': legacy }, {}, 'radius-alias'],
    ['empty modern store entry takes precedence', { radius: legacy }, { radius: { models: [], checkedAt: now } }, 'radius'],
    ['does not import from an API key', { 'radius-alias': { type: 'api_key', key: 'synthetic-key', gatewayConfig } }, {}, 'radius-alias'],
    ['ignores invalid gateway config', { 'radius-alias': { ...oauth, gatewayConfig: { models: [chat] } } }, {}, 'radius-alias'],
    ['ignores empty gateway config', { 'radius-alias': { ...oauth, gatewayConfig: { ...gatewayConfig, models: [] } } }, {}, 'radius-alias'],
  ]) {
    await writeFile(authPath, '{}');
    const credentials = AuthStorage.create(authPath);
    for (const [id, credential] of Object.entries(entries)) await credentials.modify(id, () => credential);
    const auth = await readFile(authPath, 'utf8');
    const modelsStore = new InMemoryCodingAgentModelsStore();
    for (const [id, entry] of Object.entries(stored)) await modelsStore.write(id, entry);
    const runtime = await ModelRuntime.create({ credentials, modelsPath, modelsStore });
    const credential = await credentials.read(provider);
    const persisted = await modelsStore.read(provider);
    if (persisted?.checkedAt !== undefined) persisted.checkedAt = now;
    cases.push({ name, provider, auth, credential, stored, persisted, models: runtime.getModels(provider), authAfter: await readFile(authPath, 'utf8') });
  }
  const text = `{"config":${JSON.stringify(config)},"now":${now},"cases":[\n${cases.map(c => JSON.stringify(c)).join(',\n')}\n]}\n`;
  if (process.argv.includes('--write')) {
    await writeFile(new URL('legacy-radius.json', import.meta.url), text, { flag: 'wx' });
  } else {
    process.stdout.write(text);
  }
});
