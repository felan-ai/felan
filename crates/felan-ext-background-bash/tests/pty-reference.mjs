import { createHash } from 'node:crypto';
import { BackgroundBashCoordinator } from '../../../original/packages/ext-background-bash/dist/coordinator.js';
const cases = [
  [[0xef], [0xbb,0xbf,0xf0], [0x9f], [0x8c,0x8d]],
  [[0xff,0xe2], [0x98], [0x83,0xc0]],
  [[0xe5], []],
  ['🌍'.repeat(2*1024*1024+10),'x'],
];
const snapshots = [];
for (const chunks of cases) {
  let content = Buffer.alloc(0), running=true;
  const process = { pid:123, async read(offset){return {output:content.subarray(offset),nextOffset:content.length,running,...(!running&&{exitCode:0})};}, async terminate(){running=false;}, async dispose(){} };
  const runtime = {terminals:{async startShell(){return process;}}};
  const coordinator = new BackgroundBashCoordinator(runtime);
  await coordinator.start('test','unused');
  const seen=[];
  for(const [index,chunk] of chunks.entries()){
    content=Buffer.concat([content,Buffer.from(chunk)]);running=index+1<chunks.length;
    const snap=await coordinator.read('test');seen.push({length:Buffer.byteLength(snap.output),digest:createHash('sha256').update(snap.output).digest('hex')});
  }
  snapshots.push(seen); await coordinator.shutdown();
}
console.log(JSON.stringify(snapshots,null,2));
