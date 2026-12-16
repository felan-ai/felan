import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
const dist = new URL('../../../original/packages/ext-claude-code/dist/', import.meta.url);
const dir = await mkdtemp('/tmp/felan-claude-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const data = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, data);
  else if (await readFile(file, 'utf8') !== data) throw new Error(`Difference in ${path}`);
}
try {
  for (const key of ['HOME','CLAUDE_CONFIG_DIR','PI_CODING_AGENT_DIR','FELAN_AGENT_DIR']) {
    process.env[key] = join(dir, key);
    await mkdir(process.env[key]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG;
  delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
  await access(new URL('index.js',dist)).catch(() => { console.error('Skipping: build packages/ext-claude-code first'); process.exitCode = 77; });
  if (!process.exitCode) {
    const { ANTHROPIC_MODELS, CLAUDE_CODE_MODELS, claudeCodeModelId, longContextSettings } = await import(new URL('bridge/models.js', dist));
    const { activateClaudeCodeBridge } = await import(new URL('index.js', dist));
    const catalog = {
      models: CLAUDE_CODE_MODELS.map(m => ({...m, provider:'claude-code', api:'claude-code', baseUrl:'claude-code'})),
      midEffort: ANTHROPIC_MODELS.filter(m=>m.compat?.supportsMidConvoEffort === true).map(m=>m.id),
    };
    const source = JSON.parse(await readFile(new URL('../src/catalog.json', import.meta.url), 'utf8'));
    if (JSON.stringify(source) !== JSON.stringify(catalog)) {
      const index = catalog.models.findIndex((model, i) => model.id !== source.models[i]?.id);
      console.error(`Product source differs: src/catalog.json models.${index}.id: ${source.models[index]?.id} != ${catalog.models[index]?.id}; left unchanged`);
      if (process.argv.includes('--check-catalog')) throw new Error('Product catalog differs from the original');
    }
    const matrix = [];
    for (const settings of [{}, {plan:'max'}, {plan:'pro',longContextExtraUsage:true}, {forceTwoHundredK: ['claude-opus-5','claude-fable-5-2']}]) {
      for (const offered of [[], CLAUDE_CODE_MODELS.map(m=>({value:m.id})), [{value:'opus',resolvedModel:'claude-opus-5[1m]'}, {value:'claude-haiku-4-5-20251101'},{value:'missing'}]]) {
        const hooks = [];
        activateClaudeCodeBridge({ on(name) {hooks.push(name)}, registerProvider(name,config) {
          matrix.push({settings, offered, hooks, name, apiKey:config.apiKey, models:config.models.map(m=>({...m,provider:name,api:config.api,baseUrl:config.baseUrl}))});
        } }, {settings,supportedModels:offered,agentDir:dir});
      }
    }
    await record('provider-cases.json', matrix);
    const {default:extension}=await import(new URL('index.js',dist));
    const {__test}=await import(new URL('bridge/index.js',dist));
    const cli=[];
    for (const settings of [{},{plan:'max'},{longContextExtraUsage:true},{forceTwoHundredK:['claude-opus-5','claude-future-9']},{forceTwoHundredK:'malformed'}]) {
      for(const id of [...CLAUDE_CODE_MODELS.map(m=>m.id),'claude-future-9'])cli.push({id,settings,result:claudeCodeModelId({id,contextWindow:1e6},longContextSettings(settings))});
    }
    const levels=[];
    for(const m of CLAUDE_CODE_MODELS) {
      const model={...m,provider:'claude-code'};
      for(const level of [null,'off','minimal','low','medium','high','xhigh','max'])levels.push({id:m.id,level,effort:__test.effortForReasoning(model,level??undefined)??null,native:extension.execution().supportsNativeThinkingUpdates(model)});
    }
    await record('model-policy.json',{cli,levels});
  }
} finally { await rm(dir, {recursive:true,force:true}); }
