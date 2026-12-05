import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { core, inReferenceEnvironment } from '../scripts/reference.mjs';

assert.equal(process.version, 'v22.23.4');
await inReferenceEnvironment(async () => {
  globalThis.fetch = async () => { throw Error('Unexpected network request'); };
  const [{ ModelRuntime }, { AuthStorage }] = await Promise.all([
    import(new URL('model-runtime.js', core)), import(new URL('auth-storage.js', core)),
  ]);
  const env = {
    ANTHROPIC_FEDERATION_RULE_ID: 'fixture-rule', ANTHROPIC_ORGANIZATION_ID: 'fixture-org',
    ANTHROPIC_IDENTITY_TOKEN_FILE: '<identity>', ANTHROPIC_SERVICE_ACCOUNT_ID: 'fixture-service-account',
    ANTHROPIC_WORKSPACE_ID: 'fixture-workspace', ANTHROPIC_PROFILE: 'unused-profile',
  };
  const apiKey = { ANTHROPIC_API_KEY: 'fixture-ambient-key' };
  const oauthToken = { ANTHROPIC_OAUTH_TOKEN: 'fixture-oauth-token' };
  const authToken = { ANTHROPIC_AUTH_TOKEN: 'fixture-auth-token' };
  const cases = [
    { name: 'environment federation', env },
    { name: 'request workspace overrides the environment', env, requestEnv: { ANTHROPIC_WORKSPACE_ID: 'request-workspace' } },
    { name: 'incomplete federation is unconfigured', env: { ...env, ANTHROPIC_IDENTITY_TOKEN_FILE: '' } },
    { name: 'api key wins over federation', env: { ...env, ...apiKey } },
    { name: 'environment OAuth token wins over api key', env: { ...env, ...apiKey, ...oauthToken } },
    { name: 'environment bearer wins over both keys', env: { ...env, ...apiKey, ...oauthToken, ...authToken } },
    { name: 'stored key wins over environment bearer', env: { ...env, ...authToken }, credential: { type: 'api_key', key: 'fixture-stored-key' } },
  ];
  for (const c of cases) {
    Object.assign(process.env, c.env);
    try {
      const runtime = await ModelRuntime.create({
        modelsPath: null, credentials: AuthStorage.inMemory(c.credential ? { anthropic: c.credential } : {}),
        allowModelNetwork: false, refreshOnCreate: false,
      });
      const resolution = await runtime.getAuth('anthropic', { env: c.requestEnv });
      c.expected = resolution ? { ...resolution.auth, env: resolution.env } : null;
    } finally {
      for (const key of Object.keys(c.env)) delete process.env[key];
    }
  }
  const path = new URL('federation-auth.json', import.meta.url);
  const bytes = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(path, bytes);
  else assert.equal(await readFile(path, 'utf8'), bytes, 'Anthropic auth selection recording changed');
  console.log(`Anthropic catalog auth: ${cases.length} cases.`);
});
