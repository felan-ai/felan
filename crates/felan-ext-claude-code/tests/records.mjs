import {readFileSync,realpathSync} from 'node:fs';
import {join} from 'node:path';
export function history(cwd,sid){
 const hash=realpathSync(cwd).normalize('NFC').replace(/[^a-zA-Z0-9]/g,'-');
 const rows=readFileSync(join(process.env.CLAUDE_CONFIG_DIR,'projects',hash,sid+'.jsonl'),'utf8').trim().split('\n').map(l=>JSON.parse(l));
 const ids=new Map(rows.map((row,i)=>[row.uuid,i]));
 return rows.map(({uuid,parentUuid,sessionId,timestamp,cwd,slug,requestId,message,...row})=>({uuid:ids.get(uuid),parentUuid:parentUuid==null?null:ids.get(parentUuid),sessionId:sessionId===sid,timestamp:Number.isFinite(Date.parse(timestamp)),slug:!!slug,...(requestId?{requestId:requestId.startsWith('req_syn_')}:{}),message:{...message,...(message.id?{id:message.id.startsWith('msg_syn_')}: {})},...row}));
}
