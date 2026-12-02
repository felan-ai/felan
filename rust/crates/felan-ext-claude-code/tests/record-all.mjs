import {existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
if (!existsSync(new URL('../../../../packages/ext-claude-code/dist/index.js',import.meta.url))) {
  console.error('Skipping Claude Code oracles: built TypeScript dist is missing');
  process.exit(77);
}
for (const name of ['generate','activation','provider-record','managed','inspect','sdk-entry','probe','history','helper-cases','queue','prompts','transcript','logging','streams','auth','live','recovery','races']) {
  const child=spawnSync(process.execPath,[fileURLToPath(new URL(`${name}.mjs`,import.meta.url)),...process.argv.slice(2)],{stdio:'inherit'});
  if(child.error)throw child.error;
  if(child.status!==0)process.exit(child.status??1);
}
