import { envApiKeyAuth } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/auth/helpers.js';
import { resolveProviderAuth } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/auth/resolve.js';
import { AuthStorage } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/auth-storage.js';

export async function recordKeys() {
  const cases = [
    { key: 'fixture literal' },
    { key: '${FIXTURE_KEY}:$FIXTURE_SUFFIX/$$/$!/${}/$0/$', env: { FIXTURE_KEY:'scoped' }, ambient:{ FIXTURE_SUFFIX:'ambient' } },
    { key:'unclosed ${FIXTURE_KEY', ambient:{} },
    { key:'$FIXTURE_KEY/missing-$MISSING', ambient:{ FIXTURE_KEY:'ambient' } },
    { key:'$MISSING', ambient:{ FIXTURE_A:'fallback' } },
    { key:'$FIXTURE_KEY', env:{ FIXTURE_KEY:'local' }, overrides:{ env:{ FIXTURE_KEY:'overlay' } } },
    { key:'$FIXTURE_KEY', overrides:{ apiKey:'$OVERRIDE', env:{ FIXTURE_KEY:'scoped' } } },
    { ambient:{ FIXTURE_A:'first', FIXTURE_B:'second' } },
    { ambient:{ FIXTURE_A:' ', FIXTURE_B:'second' } },
    { ambient:{ FIXTURE_A:'ambient' }, overrides:{ env:{ FIXTURE_A:'overlay' } } },
    { credential:{ type:'oauth', access:'fixture', refresh:'fixture', expires:1234 }, ambient:{ FIXTURE_A:'must not use' } },
  ];
  for (const spec of cases) {
    const { key, env, ambient = {}, overrides, credential = key === undefined ? undefined : { type:'api_key', key, env } } = spec;
    const store = AuthStorage.inMemory(credential ? { fixture:credential } : {});
    Object.assign(process.env, ambient);
    try {
      const provider = { id:'fixture', auth:{ apiKey:envApiKeyAuth('Fixture key',['FIXTURE_A','FIXTURE_B']) } };
      const ctx = { async env(name){return ambient[name]?.trim() ? ambient[name] : undefined;}, async fileExists(){return false;} };
      spec.result = await resolveProviderAuth(provider,store,ctx,overrides) ?? null;
    } finally {for(const key of Object.keys(ambient)) delete process.env[key];}
  }
  return cases;
}
