import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { getBuiltinModel, getBuiltinModels } = await import(new URL('providers/all.js', ai));
  const { resolveModelReference, resolveCliModel, resolveModelScopeFromModels, findInitialModel, defaultModelPerProvider } = await import(new URL('model-resolver.js', core));
  const models = ['anthropic', 'openai', 'azure', 'deepseek', 'mistral', 'openrouter'].map(p => getBuiltinModel(p, defaultModelPerProvider[p]));
  models.push(...getBuiltinModels('opencode'));
  const add = (provider, id, name = id) => models.push({ ...models[0], provider, id, name, headers: { 'X-Fixture': provider }, baseUrl: 'https://fixture.invalid' });
  for (const [provider, ids] of Object.entries({ team: ['shared','bracket[1m]','nova:high','nova','moon-20260827','moon-20260910','moon-old','deep/x','hidden/.model'], 'team/us': ['shared','Ömega','deep/x/y'], relay: ['shared','team/shared','moon-20261122','moon-latest'], lone: ['n1','n2'] })) {
    for (const id of ids) add(provider, id, id === 'n1' ? 'Unique Display Title' : id);
  }
  const cases = [];
  const keysets = [[], ['team'], ['team/us','relay'], ['team','team/us','relay']];
  const refs = ['shared','team/shared','team / shared','team/us / SHARED','relay/team/shared','bracket[1m]','nova:high','nova:low','nova:nope:low','nova:xhigh:max','team/unlisted:high','moon','moon-l',' dated ','Display Title','gpt-6.2-sol','anthropic/claude-opus-5-5:high','ÖMEGA','team/us/deep/x/y', ' / ', '', 'missing'];
  for (const usable of keysets) {
    const authed = p => usable.includes(p);
    for (const [i,text] of refs.entries()) {
      for (const thinkingSuffix of ['none','strict','lenient']) {
        const request = { text, thinkingSuffix, fuzzy: thinkingSuffix !== 'none', ...(i % 7 === 0 && usable.length === 2 ? { provider:'team' } : {}) };
        cases.push({ kind:'reference', request, usable, expected:resolveModelReference(request,models,authed) });
      }
      for (const opts of [{}, { cliProvider: i%2 ? 'TEAM' : 'absent', cliThinking:'low' }, { inlineApiKey:true }]) {
        const input = { cliModel:text,...opts };
        cases.push({ kind:'cli',input,usable,expected:resolveCliModel({...input,modelRuntime:{getModels:()=>models,hasConfiguredAuth:authed}}) });
      }
    }
  }
  for (const patterns of [['*'], ['**'],['team/*:high','shared:low'], ['team/**/x*'], ['team/{moon*,nova?}'], ['m[!xz]on*'], ['[abc'], ['#comment*'], ['!team/*'], ['bracket[1m]:max'], ['none','shared','moon:nope'], ['*:bad'], ['**/.model'], ['team/deep/**','team/us/d*'], ['*(moon|old)*'], ['*:*','nova:high'], ['Öm*'], ['?1'], ['*:high','*:minimal'], ['team/moon-{20260827..20260828}*'], ['team/!(moon*|shared)*:high'], ['team/us/[[:alpha:]]*'], ['team/{moon*,deep/**}'], ['team/**/../*'], ['team/{moon*,nova?}/']]) {
    cases.push({kind:'scope',patterns,expected:resolveModelScopeFromModels(patterns,models)});
  }
  for(const usable of [[],['relay'],['openai','anthropic'],['team','anthropic'],['opencode']]) for(const patterns of [[], ['shared:low'],['n1']]) for(const isContinuing of [false,true]) {
    const input={isContinuing,defaultProvider:'team',defaultModelId:'shared',defaultThinkingLevel:'high',modelThinkingLevels:{'team/shared':'xhigh','lone/n1':'off'}};
    const {scopedModels}=resolveModelScopeFromModels(patterns,models);
    const modelRuntime={getModel:(p,id)=>models.find(m=>m.id===id&&m.provider===p),hasConfiguredAuth:p=>usable.includes(p),getAvailableSnapshot:()=>models.filter(m=>usable.includes(m.provider))};
    cases.push({kind:'initial',patterns,input,usable,expected:await findInitialModel({...input,scopedModels,modelRuntime})});
  }
  process.stdout.write(JSON.stringify({models,cases}));
});
