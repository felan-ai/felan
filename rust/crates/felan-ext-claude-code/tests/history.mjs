import {readFile,writeFile} from 'node:fs/promises';
import {convertPiMessages} from '../../../../packages/ext-claude-code/dist/bridge/convert.js';
const user=content=>({role:'user',timestamp:0,content});
const assistant=(content,provider='other')=>({role:'assistant',content,provider,model:'fixture',api:'mock',timestamp:0,stopReason:'stop',usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}}});
const text=text=>({type:'text',text}),image={type:'image',data:'eA==',mimeType:'image/png'},thought={type:'thinking',thinking:'memo',thinkingSignature:'signature'};
const call=(id,name='read')=>({type:'toolCall',id,name,arguments:{from:id}});
const result=(toolCallId,content,isError=false)=>({role:'toolResult',toolName:'read',toolCallId,isError,content,timestamp:0});
const ids=['fn.read:0','second.call #@2','toolu_abc-XYZ'], batch=assistant(ids.map(id=>call(id)));
const scenarios={
 'user-content':[user(''),user([text('')]),user([text('hello'),image])],
 'assistant-content':[assistant([text(''),call('tool')]),assistant([text('')]),assistant([text('one'),text(''),text('two')])],
 'provider-thinking':[assistant([thought],'claude-code'),assistant([thought],'anthropic'),assistant([thought]),assistant([{type:'thinking',thinking:'unsigned'}],'claude-code')],
 'parallel-steered':[user('go'),batch,result(ids[0],[text('line1'),text('line2')]),user('steer'),result(ids[1],[text('failure')],true),result(ids[2],[image]),assistant([text('finished')])],
 'steer-before-results':[batch,user('steer'),...ids.map(id=>result(id,[text(id)]))],
 'tool-content':[batch,result(ids[0],[text('line 1'),thought,text('line 2')]),result(ids[1],[image,text('screenshot')]),result(ids[2],[image])],
 'result-turn-boundary':[assistant([call(ids[0])]),result(ids[0],[text('A')]),user('next'),assistant([call(ids[1])]),result(ids[1],[text('B')])],
 'tool-namespace':[assistant([call('1','read'),call('2','unserved')])],
 'already-prefixed':[assistant([call('1','mcp__custom-tools__read')])],
 'aborted-prefix':[user('first'),assistant([]),user('second'),assistant([text('next')])],
 'result-across-abort':[batch,result(ids[0],[text('first')]),assistant([]),result(ids[1],[text('next')])],
};
const tools=[{name:'read',description:'Read',parameters:{type:'object',properties:{}}}];
const cases=Object.entries(scenarios).map(([name,messages])=>{
 let result;try{result=convertPiMessages(messages,new Map(tools.map(t=>[t.name,`mcp__custom-tools__${t.name}`]))).anthropicMessages;}catch(e){result=e.message;}
 return {name,context:{messages,tools},result};
});
const file=new URL('history.json',import.meta.url), data=JSON.stringify(cases,null,2)+'\n';if(process.argv.includes('--write'))await writeFile(file,data);else if(await readFile(file,'utf8')!==data)throw Error('History conversion oracle changed');
