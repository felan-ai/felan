import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async dir => {
  const { ModelRuntime } = await import(new URL('model-runtime.js', core));
  const { ModelRegistry } = await import(new URL('model-registry.js', core));
  const { resolveCliModel } = await import(new URL('model-resolver.js', core));
  const { clampThinkingLevel } = await import(new URL('models.js', ai));
  const configs = [];
  const modelsPath = join(dir, 'models.json');
  const authPath = join(dir, 'auth.json');
  await writeFile(authPath, '{}');
  for (const withHeader of [false, true]) for (const reasoning of [false, true]) {
    const config = { providers: { fixture: {
      api:'openai-completions', baseUrl:'https://fixture.invalid/v1', apiKey:'fixture-key',
      headers: { 'X-Provider':'configured' }, authHeader: withHeader,
      models: [{ id:'shared', name:'Fixture Display', reasoning }, { id:'shared:low', headers:{ 'x-provider':'defined' } }],
      modelOverrides: { shared: { thinkingLevelMap: { high:null, xhigh:'heavy' }, headers: { 'X-Model':'override' } } },
    }, second: { api:'openai-completions', baseUrl:'https://other.invalid', models:[{id:'shared'}] } } };
    await writeFile(modelsPath, JSON.stringify(config));
    const rt = await ModelRuntime.create({modelsPath,authPath,allowModelNetwork:false});
    const registry = new ModelRegistry(rt);
    const cases = [];
    for (const text of ['fixture/shared','shared','shared:low','shared:high','fixture/display','fixture/shared:bad','fixture/unlisted:max','gpt-4.1','opencode','opencode/kimi-k2.7-code','no-such-model']) {
      for (const options of [{}, { cliProvider:'FiXTuRe' }, { inlineApiKey:true }, { cliProvider:'missing' }, { cliProvider:'second', cliThinking:'low' }]) {
        const result = resolveCliModel({ modelRuntime:rt, cliModel:text,...options });
        const expected = { ...result, ...(result.model ? {
          level:clampThinkingLevel(result.model,options.cliThinking ?? result.thinkingLevel ?? 'medium'),
          auth:await registry.getApiKeyAndHeaders(result.model),
        } : {}) };
        cases.push({text, options, expected});
      }
    }
    configs.push({config,usable:[...new Set(rt.getAvailableSnapshot().map(m=>m.provider))],cases});
  }
  process.stdout.write(JSON.stringify(configs));
});
