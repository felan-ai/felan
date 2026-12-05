const user={role:'user',timestamp:0,content:'One-off question'};
const captureKey='Bridge routing capture key';
const capture={customPrompt:'Retain the captured instructions.'};
const uncaptured='An uncaptured advisor prompt.';
const tools=[{name:'read',description:'Read',parameters:{type:'object',properties:{}}}];
const assistant={role:'assistant',content:[],provider:'claude-code',model:'test',api:'claude-code',timestamp:0,stopReason:'stop',usage:{input:0,output:0,cacheRead:0,cacheWrite:0,totalTokens:0,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}}};
export const routes = new Map();
function route(name,{systemPrompt=uncaptured,messages=[user],tools,sessionId,lifecycle,cacheRetention,record=false}={}) {
  routes.set(`routing-${name}`,{context:{messages,systemPrompt,tools},opts:{sessionId,cacheRetention,reasoning:'high'},lifecycle,...(record?{capture,captureKey}:{})});
}
for(const [id,sessionId] of [['undefined',undefined],['synthetic','felan-models:synthetic'],['untracked','untracked']]) {
  for(const [label,tools] of [['omitted',undefined],['empty',[]],['null',null]]) {
    route(`${id}-tools-${label}`,{sessionId,tools});
  }
  for(const [label,systemPrompt] of [['exact',captureKey],['embedded',`Wrapper\n${captureKey}\nInstructions.`]]) {
    route(`${id}-${label}`,{sessionId,systemPrompt,record:true});
  }
}
for(const lifecycle of ['new','resume','fork']) route(`live-uncaptured-${lifecycle}`,{sessionId:'tracked',lifecycle});
for(const sessionId of ['captured-session','child-session']) {
  for(const [label,systemPrompt] of [['exact',captureKey],['embedded',`Child wrapper\n${captureKey}\nInstructions.`]]) {
    route(`${sessionId}-${label}`,{sessionId,systemPrompt,lifecycle:'new',record:true});
  }
}
route('empty-lifecycle',{lifecycle:'new'});
route('synthetic-lifecycle',{sessionId:'felan-models:lifecycle',lifecycle:'new'});
route('tools-uncaptured',{tools});
route('multi-uncaptured',{messages:[user,user]});
route('non-user-uncaptured',{messages:[assistant]});
route('multi-exact-summary',{messages:[user,assistant,user],sessionId:'tracked',lifecycle:'new',cacheRetention:'none'});
const harness = 'You are a coding assistant running inside pi';
route('quoted-harness',{systemPrompt:`A quotation: ${harness}`});
route('documentation-link',{systemPrompt:'See docs/custom-provider.md.'});
routes.set('routing-captured-refusal',{
  context:{messages:[user],systemPrompt:harness,tools},opts:{reasoning:'high'},
  capture:{customPrompt:harness},captureKey:harness,
});
const image={type:'image',mimeType:'image/png',data:'aW1hZ2U='};
route('trailing-user-blocks',{sessionId:'blocks',lifecycle:'new',systemPrompt:'',tools,
  messages:[{...user,content:[{type:'text',text:'describe this'},image]},{...user,content:'image preview'}]});
route('malformed-image',{sessionId:'blocks',lifecycle:'new',systemPrompt:'',tools,
  messages:[{...user,content:[{type:'text',text:'ignore bad image'},{...image,data:''}]}]});
route('non-harness-keyword',{systemPrompt:'You are an advisor. Explain why pi is useful.'});
