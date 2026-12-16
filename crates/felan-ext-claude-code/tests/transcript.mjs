import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const dir = await mkdtemp('/tmp/felan-claude-transcript-');
try {
  for(const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[key]=join(dir,key); await mkdir(process.env[key]);
  }
  const {__test:{toBridgeContext,promptCaptures}} = await import('../../../original/packages/ext-claude-code/dist/bridge/index.js');
  const {extractAllToolResults} = await import('../../../original/packages/ext-claude-code/dist/bridge/extract-tool-results.js');
  const user = (content='go') => ({role:'user',content,timestamp:0});
  const system = fields => ({role:'system',content:'',timestamp:0,...fields});
  const read={name:'read',description:'Read',parameters:{}}, grep={name:'grep',description:'Search',parameters:{}};
  const builtIns={preamble:'P',tools:'T',rules:'R',docs:'D',cwd:'/w'};
  const customMcp='<mcp_servers>Connected servers</mcp_servers>', customStyle='<output_style>Keep replies short.</output_style>';
  const capture={key:['Base instructions.','Preamble','/recorded',customMcp,customStyle].join('\n\n'),sections:{mcp_servers:'Connected servers',output_style:'Keep replies short.'}};
  const custom = style => ({content:'Base instructions.',sections:{cwd:'/recorded',preamble:'Preamble',output_style:style,mcp_servers:customMcp}});
  promptCaptures.record(capture.key,{contextFiles:[],skills:[],sections:capture.sections},'turn_start');
  const messages = {
    'delete-readd': [system({toolsAdded:[read]}),system({sections:builtIns}),system({sections:{skills:'S'}}),system({sections:{skills:null}}),system({sections:{skills:'S'}}),user()],
    'unknown-section': [system({sections:{environment:'E',...builtIns}}),user()],
    'late-custom': [system({sections:{...builtIns,project_context:'C',skills:'S'}}),system({sections:{addendum:'A',mcp_servers:'M'}}),user()],
    'custom-after-built-ins': [system({sections:{preamble:'P',tools:'T',myextension:'X',cwd:'/w'}}),user()],
    'recorded-order': [system(custom(customStyle)),user()],
    'same-length-changed': [system(custom(customStyle.replace('short','plain'))),user()],
    'model-before-cwd': [system({sections:{cwd:'/w',preamble:'P',model:'Model information'}}),user()],
    'canonical-head': [system({sections:{...builtIns,skills:'S'}}),user()],
    'block-content': [system({content:[{type:'text',text:'A'},{type:'text',text:'B'}]}),system({sections:{cwd:'/w'},content:'Follow-up instructions.'}),user()],
    'tool-readd': [system({toolsAdded:[read,grep]}),system({toolsRemoved:[{name:'read'}]}),system({toolsAdded:[read]}),user()],
  };
  const contexts=Object.entries(messages).map(([name,messages])=>({name,input:{messages}}));
  contexts.push({name:'systemless',input:{messages:[user()],systemPrompt:'P',tools:[]}});
  const assistant = {role:'assistant',content:[],provider:'claude-code',model:'test',api:'claude-code',timestamp:0,stopReason:'toolUse',usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}}};
  const result = (toolCallId, isError=false) => ({role:'toolResult',toolCallId,isError,toolName:'read',content:[{type:'text',text:toolCallId}],timestamp:0});
  const toolResults = {
    'stop-at-previous-turn':[user(),assistant,result('old'),assistant,result('next 1'),result('next 2',true)],
    'walk-past-early-steers':[user(),assistant,user('steer'),result('1'),result('2',true),user('steer again'),result('3'),user('last steer')],
    'no-results':[assistant,user('nothing')],
    'empty':[],
  };
  const document={capture, contexts:contexts.map(row=>({...row,expected:toBridgeContext(row.input)})),toolResults:Object.entries(toolResults).map(([name,messages])=>({name,messages,expected:extractAllToolResults(messages).results}))};
  const data=JSON.stringify(document,null,2)+'\n';
  const target=new URL('./cli-transcript.json',import.meta.url);
  if(process.argv.includes('--write')) await writeFile(target,data);
  else if(await readFile(target,'utf8')!==data) throw Error('Claude transcript oracle changed');
} finally { await rm(dir,{recursive:true,force:true}); }
