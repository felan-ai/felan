import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { files, repo } from './run.mjs';

export const marker = '<!-- recorder inventory -->';

export function inventory(root, manifest) {
  const outputs = new Map();
  for (const recorder of manifest.recorders) for (const path of recorder.writes) {
    for (const file of files(root, path)) {
      const entries = outputs.get(file) ?? [];
      entries.push(recorder);
      outputs.set(file, entries);
    }
  }
  const tests = (recorders, file) => [...new Set(recorders.flatMap(recorder => (recorder.replaysByFile?.[file] ?? recorder.replays).map(replay => `\`${replay.crate} ${replay.target === 'lib' ? '--lib' : `--test ${replay.target}`}\``)))].join(', ');
  const rows = [...outputs].sort(([a], [b]) => a.localeCompare(b));
  const unrecorded = files(root, 'crates').filter(file => /\.(?:jsonl?|gz|bin|txt|png|jpe?g|gif|webp)$/.test(file) && !outputs.has(file));
  const lines = [marker, '', '## Recorded files and replay targets', '', 'Each row names the recorder that writes the file and the Rust test targets that replay its recorder\'s outputs. A library target uses `--lib`. The commands run from the repository root.', '', '| File | Recorder | Replay targets |', '| --- | --- | --- |'];
  for (const [file, entries] of rows) lines.push(`| \`${file}\` | ${entries.map(entry => `\`${entry.id}\``).join(', ')} | ${tests(entries, file) || 'No Rust replay found'} |`);
  lines.push('', '## Data without a recorder', '', 'These checked-in data files have no writer in the manifest. This list includes hand-authored inputs and difference descriptions, not only expected results. A live oracle that writes only to a test\'s temporary directory is not a checked-in recorder.', '', '| File | Replay or purpose |', '| --- | --- |');
  for (const file of unrecorded) {
    const known = (manifest.unrecorded ?? []).find(entry => entry.path === file);
    lines.push(`| \`${file}\` | ${known?.replays?.length ? tests([known], file) : known?.reason ?? 'No recorder identified; inspect the file before replacing it.'} |`);
  }
  lines.push('', '## Recordings without a Rust replay', '', '| File | Recorder |', '| --- | --- |');
  for (const [file, entries] of rows) if (!tests(entries, file)) lines.push(`| \`${file}\` | ${entries.map(entry => `\`${entry.id}\``).join(', ')} |`);
  return lines.join('\n') + '\n';
}

export function checkInventory(root = repo) {
  const manifest = JSON.parse(readFileSync(new URL('manifest.json', import.meta.url)));
  const path = new URL('README.md', import.meta.url);
  const readme = readFileSync(path, 'utf8');
  const head = readme.split(marker)[0];
  const expected = head + inventory(root, manifest);
  if (readme !== expected) throw Error('Recorder inventory changed. Run node migration/tools/recorders/inventory.mjs --write');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const path = new URL('README.md', import.meta.url);
  if (process.argv[2] === '--write' && process.argv.length === 3) {
    const manifest = JSON.parse(readFileSync(new URL('manifest.json', import.meta.url)));
    writeFileSync(path, readFileSync(path, 'utf8').split(marker)[0] + inventory(repo, manifest));
  } else if (process.argv.length === 2) checkInventory();
  else throw Error('Usage: node migration/tools/recorders/inventory.mjs [--write]');
}
