export async function collectImages(pkg, record) {
  const provider=pkg.createCodexImageProvider({available:async()=>true,resolveToken:async()=>undefined});
  const models=provider.getAllModels(), model=models[0];
  const token=claims=>`fixture.${Buffer.from(JSON.stringify(claims)).toString('base64url')}.fixture`;
  const key=token({'https://api.openai.com/auth':{chatgpt_account_id:'fixture-account'}});
  const image={type:'image',mimeType:'image/png',data:'AQ=='},text={type:'text',text:'  draw  '};
  const cases=[];
  const run=async(opts={})=>{
    const {apiKey=key, input=[text],id=model.id,status=200,raw,abort,netError,hasId,timeout,payload={data:[{b64_json:'AQ=='}]}}=opts;
    const signal=new AbortController();if(abort==='before')signal.abort();
    let sent;
    const originalTimeout=AbortSignal.timeout;
    const timer=new AbortController();if(timeout)AbortSignal.timeout=()=>timer.signal;
    let result;
    try { result=await provider.generateImages(models.find(m=>m.id===id),{input},{apiKey,signal:signal.signal,fetch:async(url,r)=>{
      sent={url,method:r.method,headers:Object.fromEntries(r.headers),body:r.body};
      if(timeout){timer.abort();throw Error('timeout');}
      if(abort==='during')signal.abort(); if(netError)throw Error('private fixture error');
      return new Response(raw??JSON.stringify(payload),{status,headers:hasId?{'x-codex-imagegen-request-id':'fixture-id'}:{}});
    }}); } finally { AbortSignal.timeout=originalTimeout; }
    delete result.timestamp;
    cases.push({id,input,apiKey,status,raw,payload,abort,netError,hasId,timeout,sent,result});
  };
  await run({hasId:true,payload:{data:[{b64_json:'AQ=='},{b64_json:'AQID'}],usage:{input_tokens:0,output_tokens:2,total_tokens:2}}});await run({input:[text,image,text],id:models[1].id});
  for(const n of [5,6])await run({input:[...Array(n).fill(image),text]});
  for(const apiKey of ['', ' ', 'no-account', token({}),token({'https://api.openai.com/auth':{chatgpt_account_id:1}}),token({'https://api.openai.com/auth':{chatgpt_account_id:'   '}}), 'a.A+/=.b'])await run({apiKey});
  for(const input of [[],[image],[{type:'text',text:' '}]] )await run({input});
  for(const status of [401,403,429,500]) await run({status});
  await run({raw:'bad json'});await run({netError:true});await run({abort:'before'});await run({abort:'during'});await run({timeout:true});
  for(const payload of [null,{}, {data:[]},{data:null},{data:[{}]}, ...['','%%%%','AQ','AQI','AQ=','A===','A=AA','====','AQ==\n','AQ-_','AQ==','AQI=','AQID','AR==','AQJ=',4].map(b64_json=>({data:[{b64_json}]}))]) await run({payload});
  for(const [bytes,format] of [[[137,80,78,71,13,10,26,10],'jpeg'],[[255,216,255,224],'png'],['RIFFxxxxWEBP','png'],['GIF87a','png'],['GIF89a','png'], ...['png','jpeg','gif','webp','unknown',{},null].map(f=>[[1,2,3],f])])await run({payload:{output_format:format,data:[{b64_json:Buffer.from(bytes).toString('base64')}]}});
  for(const usage of [{},null,{input_tokens:-1,output_tokens:3,total_tokens:3},{input_tokens:1,output_tokens:-1,total_tokens:0},{input_tokens:1,output_tokens:1,total_tokens:-1},{input_tokens:'1',output_tokens:0,total_tokens:1},{input_tokens:0,output_tokens:0,total_tokens:0}])await run({payload:{usage,data:[{b64_json:'AQ=='}]}});
  await record('images.json',cases);
  await collectAuth(pkg,record);
}
export async function collectAuth(pkg,record){
  const cases=[];
  for(const initial of ['true','false','rejected','absent','disabled']){
    let p,lookups=0,handlers=[];
    await pkg.default({runtime:{},config:{imageGeneration:initial!=='disabled'},services:{get:()=>initial==='absent'?undefined:{getAvailable:async()=>{lookups++;if(initial==='rejected')throw Error('fixture rejected');return initial==='true'?[{}]:[];}}},on:(name,cb)=>{if(name==='session_start')handlers.push(cb)},events:{on(){}},registerTool(){},registerProvider:provider=>p=provider,getActiveTools:()=>[],setActiveTools(){}});
    const opts={signal:new AbortController().signal};const inspect=async(tag)=>{const configured=!!await p.auth.apiKey.check(opts);const token=(await p.auth.apiKey.resolve(opts))?.auth.apiKey??null;return {tag,configured,token,images:configured?p.getAllModels().map(({id,name,api,provider,input,output,cost})=>({id,name,api,provider,input,output,cost})):[]};};
    const checks=[];let error;
    if(p){checks.push(await inspect('initial'), await inspect('initial-again'));for(const token of ['  fixture-one  ',undefined,'fixture-next']){for(const handler of handlers)await handler({},{modelRegistry:{getProviderAuthStatus:()=>({configured:!!token}),getProviderAuth:async()=>token?{auth:{apiKey:token}}:undefined}});checks.push(await inspect(token??'none'));}
      error=(await p.streamSimple({id:'gpt-image-2',api:p.id,provider:p.id},{messages:[]}).result()).errorMessage;
    }
    cases.push({initial,registered:!!p,lookups,checks,error});
  }
  await record('auth.json',cases);
}
