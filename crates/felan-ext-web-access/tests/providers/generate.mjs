import { createServer } from 'node:http';
import { once } from 'node:events';
import { readFile,writeFile } from 'node:fs/promises';
import { register } from 'node:module';

register(new URL('loader.mjs', import.meta.url));
let searchProviders;
try {
  ({ searchProviders } = await import('../../../../original/packages/ext-web-access/dist/providers.js'));
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
  console.error('Skipping live provider oracle: built TypeScript or its dependencies are missing.');
  process.exit(0);
}

for (const name of ['SEARXNG_BASE_URL', 'OPENAI_API_KEY', 'EXA_API_KEY', 'BRAVE_API_KEY']) delete process.env[name];
let replies = [];
let requests = [];
const server = createServer(async (req, res) => {
  let body = '';
  for await (const chunk of req) body += chunk;
  const headers = JSON.parse(req.headers['x-fixture-headers']);
  const index=Number(req.headers['x-fixture-index']);
  requests[index]={ url: req.headers['x-original-url'], method: req.method, body: body || null, headers };
  const reply = replies[index];
  if (!reply) { res.writeHead(500).end(); return; }
  res.writeHead(reply.status || 200, { 'content-type': 'application/json', ...(reply.transportError ? {'x-fixture-error': reply.transportError}: {}) }).end(reply.size ? 'x'.repeat(reply.size) : reply.body);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
process.env.PROVIDER_FIXTURE_URL = `http://127.0.0.1:${server.address().port}/`;
const json = (body, status) => ({ status: status || 200, body: JSON.stringify(body) });
const codexToken = `header.${Buffer.from(JSON.stringify({'https://api.openai.com/auth':{chatgpt_account_id:'account-1'}})).toString('base64url')}.signature`;
const base = { searxngBaseUrl: 'https://search.example' };
const result = { title: 'Title', url: 'https://result.example/path', content: 'hello' };
const cases = [
  { name: 'searxng-results', selection: 'searxng', config: base, options: {numResults: 4}, replies: [json({results:[result,{...result,url:'https://RESULT.example:443/path#frag'},{url:'javascript:alert(1)'},{url:'https://u:p@result.example/'}]})] },
  { name: 'searxng-filter', selection: 'searxng', config: base, options: {numResults: 2, recencyFilter:'week', domainFilter:['result.example','-blocked.example']}, replies: [json({results:[result,{url:'https://other.example/'},{url:'https://blocked.example/'}]})] },
  { name: 'searxng-http', selection: 'searxng', config: base, options: {numResults: 4}, replies: [json({}, 503)] },
  { name: 'searxng-invalid-json', selection: 'searxng', config: base, options: {numResults: 4}, replies: [{status:200,body:'invalid'}] },
  { name: 'unavailable-array', selection: ['searxng','brave'], config: base, options: {numResults: 4}, replies: [json({results:[result]})] },
  { name: 'brave-direct', selection: 'brave', config: {braveApiKey:'brave-key'}, options: {numResults: 3, domainFilter:['result.example'], recencyFilter:'day'}, replies: [json({web:{results:[{title:'Brave',url:result.url,description:'snippet'}]}})] },
  { name: 'exa-api', selection: 'exa', config: {exaApiKey:'exa-key'}, options: {numResults: 3, domainFilter:['result.example','-bad.example']}, replies: [json({results:[{url:result.url,highlights:['alpha','beta']} ]})] },
  { name: 'exa-mcp-json', selection: 'exa', config: {}, options: {numResults: 3}, replies: [json({result:{content:[{type:'text',text:JSON.stringify({results:[{title:'Exa',url:result.url,text:' one  two '}]})}]}})] },
  { name: 'exa-multiline',selection:'exa',config:{},options:{numResults:3},replies:[json({result:{content:[{type:'text',text:`Title: One\nURL: ${result.url}\nHighlights: \n\n  first line\nsecond line\n---\nTitle: Two\nURL: https://result.example/2\nText:\nlast`}]}})] },
  { name: 'exa-mcp-text', selection: 'exa', config: {}, options: {numResults: 3}, replies: [json({result:{content:[{type:'text',text:`Title: Exa\nURL: ${result.url}\nText:\nhello world\n---`}]}})] },
  { name: 'exa-fallback', selection: 'exa', config: {}, options: {numResults: 3, domainFilter:['result.example']}, replies: [json({}, 500),json({result:{content:[{type:'text',text:`Title: Exa\nURL: ${result.url}\nText:\nhello\n---`}]}})] },
  { name: 'openai-codex', selection:'openai', config:{}, registry:true, options:{numResults:3}, replies:[json({output:[{type:'web_search_call',action:{sources:[{url:result.url,title:'Codex'}]}}]})] },
  { name: 'openai-direct', selection: 'openai', config: {openaiApiKey:'openai-key'}, options: {numResults: 3, recencyFilter:'year', domainFilter:['result.example']}, replies: [json({output:[{type:'message',content:[{annotations:[{type:'url_citation',title:'OpenAI',url:result.url}]}]}]})] },
  { name: 'openai-sse', selection: 'openai', config: {openaiApiKey:'openai-key'}, options: {numResults: 3}, replies: [{status:200,body:`data: ${JSON.stringify({type:'response.output_item.done',item:{type:'web_search_call',action:{sources:[{url:result.url,title:'Source',snippet:'excerpt'}]}}})}\n\n`}] },
  { name: 'openai-empty', selection: 'openai', config: {openaiApiKey:'openai-key'}, options: {numResults: 3}, replies: [json({output:[]})] },
  { name: 'auto-fallback', selection: 'auto', config: base, options: {numResults: 3}, replies: [json({},503),json({result:{content:[{type:'text',text:`Title: Exa\nURL: ${result.url}\nText:\nhello\n---`}]}})] },
  { name: 'all', selection:'all', config:{...base, exaApiKey:'exa-key', braveApiKey:'brave-key'}, options:{numResults:3}, replies:[json({results:[result]}),json({results:[{url:result.url,title:'Exa'}]}),json({web:{results:[{url:result.url,title:'Brave'}]}})] },
  { name: 'unavailable-strict', selection:'brave', config:{}, options:{numResults:3}, replies:[] },
  { name:'invalid-endpoint',selection:'searxng',config:{searxngBaseUrl:'file:///etc/passwd'},options:{numResults:5},replies:[] },
  { name:'untrusted-model',selection:'openai',config:{},registry:'untrusted',options:{numResults:5},replies:[] },
  { name:'body-limit',selection:'searxng',config:base,options:{numResults:5},replies:[{status:200,size:2*1024*1024+1}] },
  { name:'redact',selection:'searxng',query:'private search query',config:{...base,searxngHeaders:{Authorization:'fixture-header'}},options:{numResults:5},replies:[{status:200,transportError:'Rejected redirect: token=fixture-header&q=private%20search%20query&raw=private+search+query'}] },
  { name: 'invalid-header', selection: 'searxng', config: {...base,searxngHeaders:{'bad header':'secret'}}, options: {numResults: 3}, replies: [] },
];
for (const item of cases) {
  requests = []; replies = [...item.replies]; globalThis.fixtureIndex=0;
  const modelRegistry = item.registry ? {getAll:()=>[{provider:'openai-codex',id:'gpt-5.6-terra',baseUrl:item.registry==='untrusted'?'https://proxy.example/':'https://chatgpt.com/backend-api'}],hasConfiguredAuth:()=>true,getApiKeyAndHeaders:async()=>({ok:true,apiKey:codexToken,headers:{'x-pi-auth':'yes','x-pi-removed':null}})} : {getAll:()=>[],hasConfiguredAuth:()=>false};
  if (item.registry) item.openaiAuth = {apiKey:codexToken,model:'gpt-5.6-terra',headers:[['x-pi-auth','yes']],codex:true};
  const env = { config:item.config, runtime:{kind:'host',cwd:'/workspace'}, ctx:{modelRegistry} };
  try { item.expected = await searchProviders(item.query??'query', item.selection, item.options, env); }
  catch (error) { item.thrown = error.message; }
  item.requests = requests;
}
server.close();
const path=new URL('matrix.json',import.meta.url);
const text=JSON.stringify(cases,null,2)+'\n';
if(process.argv.includes('--write')) await writeFile(path,text);
else if(text!==await readFile(path,'utf8')) throw Error('Stale provider matrix');
