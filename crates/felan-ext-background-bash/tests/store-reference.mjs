import { mkdtemp, mkdir, rm, readFile } from 'node:fs/promises';
import { join } from 'node:path';
const root = await mkdtemp('/tmp/felan-bash-store-oracle-');
Object.assign(process.env,{HOME:root,FELAN_AGENT_DIR:join(root,'agent'),TMPDIR:root});
try {
  const { HostAgentRuntime } = await import('../../../original/packages/agent-core/dist/host-agent-runtime.js');
  const { BackgroundBashJobStore } = await import('../../../original/packages/ext-background-bash/dist/job-store.js');
  const cwd=join(root,'workspace');await mkdir(cwd);const session=join(root,'session');await mkdir(session);
  const rt=new HostAgentRuntime(cwd,{sessionStorageRoot:session,agentStorageRoot:join(root,'agent')});
  const a=new BackgroundBashJobStore(rt,rt.storage('session')),b=new BackgroundBashJobStore(rt,rt.storage('session'));
  const cases=[];
  for(const status of ['completed','failed','killed','unknown']){
    const {meta}=await a.createJob('exit 7','pty',{noticeSession:'owner'});const id=meta.id;
    const [first,second]=await Promise.all([a.markStatus(id,{status}),b.markStatus(id,{status:'failed',exitCode:9})]);
    const bytes=await readFile(meta.completionPath,'utf8');const pid=await b.updatePid(id,1234,1234);
    const promoted=await a.markRunning(id,'pty',meta.startedAt+50);
    cases.push({first:first.status.status,second:second.status.status,unchanged:JSON.stringify(first.status)===JSON.stringify(second.status),pid:pid.info.pid,group:pid.info.processGroupId,time:pid.status.updatedAt===first.status.updatedAt&&pid.status.completedAt===first.status.completedAt,promoted:'promotedAt' in promoted.info,completionUnchanged:await readFile(meta.completionPath,'utf8')===bytes,wrong:await a.settleNotice(id,'foreign'),settled:await b.settleNotice(id,'owner'),twice:await a.settleNotice(id,'owner')});
  }
  console.log(JSON.stringify(cases,null,2));
} finally { await rm(root,{recursive:true,force:true}); }
