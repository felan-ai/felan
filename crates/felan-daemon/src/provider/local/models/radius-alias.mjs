import { createServer } from 'node:http';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { core, inReferenceEnvironment } from '../../../../../felan-catalog/scripts/reference.mjs';

await inReferenceEnvironment(async dir => {
  const { ModelRuntime } = await import(new URL('model-runtime.js', core));
  const { AuthStorage } = await import(new URL('auth-storage.js', core));
  const provider = 'radius-alias';
  const now = 1800000000000;
  const credential = { type: 'oauth', access: 'synthetic-expired', refresh: 'synthetic-refresh', expires: now - 1 };
  const credentials = AuthStorage.inMemory({ [provider]: credential, radius: { ...credential, refresh: 'other-synthetic-refresh' } });
  const reply = { access_token: 'synthetic-access-new', refresh_token: 'synthetic-refresh-new', expires_in: 610, scope: 'gateway offline_access' };
  const requests = [];
  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    requests.push({ method: req.method, path: req.url, body: Buffer.concat(chunks).toString('utf8') });
    res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(reply));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const modelsPath = join(dir, 'agent', 'models.json');
  const config = { providers: { [provider]: { name: 'Alias', oauth: 'radius', baseUrl: '{origin}/gateway/v1', models: [
    { id: 'm', api: 'pi-messages', contextWindow: 12, maxTokens: 10 },
  ] } } };
  await writeFile(modelsPath, JSON.stringify(config).replaceAll('{origin}', origin));
  const realNow = Date.now;
  try {
    Date.now = () => now;
    const models = await ModelRuntime.create({ credentials, modelsPath });
    const configured = models.hasConfiguredAuth(provider);
    const auth = await models.getAuth(models.getModel(provider, 'm'));
    const stored = await credentials.read(provider);
    const canonical = await credentials.read('radius');
    const recording = JSON.stringify({ provider, now, credential, config, reply, requests, configured, auth, stored, canonical }, null, 2) + '\n';
    if (process.argv.includes('--write')) {
      await writeFile(new URL('radius-alias.json', import.meta.url), recording, { flag: 'wx' });
    } else {
      process.stdout.write(recording);
    }
  } finally {
    Date.now = realNow;
    await new Promise(resolve => server.close(resolve));
  }
});
