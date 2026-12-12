import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { captureOffline } from './recording.mjs';

const [mode, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && ((mode === 'record' || mode === 'compare') && flag === '--daemon' && daemon === 'ts' ||
  mode === 'compare' && flag === '--daemon-cmd' && daemon),
'Usage: record-bash-foreground-cap.mjs (record | compare) --daemon ts | compare --daemon-cmd <executable>');

const scenario = JSON.parse(readFileSync(new URL('../scenarios-k15/bash-foreground-cap.json', import.meta.url), 'utf8'));
const referenceDir = new URL('../reference-k15/bash-foreground-cap/', import.meta.url);
const reference = new URL('contract.json', referenceDir);
const rows = text => text.trimEnd().split('\n').map(line => JSON.parse(line));

async function run(binary) {
  const files = await captureOffline(scenario, binary);
  const [first, , last] = rows(files['provider-requests.jsonl']).map(row => JSON.parse(row.body));
  const tool = first.tools.find(tool => tool.function.name === 'bash');
  assert(tool, 'Missing the Bash declaration');

  const transcript = rows(files['transcripts/1.jsonl']);
  const before = transcript.find(row => row.message?.toolCallId === 'call_bash')?.message;
  const notice = transcript.filter(row => row.customType === 'felan-background-bash-completion');
  assert.equal(notice.length, 1, 'Expected one stored notice');
  const started = before?.details;
  const completed = notice[0].details.job;
  assert.equal(before.isError, false);
  assert.equal(started.background, true);
  assert.match(started.id, /^bash-[0-9]{14}-[a-f0-9]{6}$/u);
  const capMs = 1000 * scenario.model.settings.extensionConfig.backgroundBash.foregroundTimeoutSeconds;
  const elapsed = before.timestamp - started.startedAt;
  assert(elapsed >= capMs, `Bash returned after ${elapsed} ms, before the ${capMs} ms cap`);
  assert.equal(completed.id, started.id, 'The same job must finish after promotion');
  assert.equal(completed.command, started.command);
  assert(last.messages.some(({ content }) => {
    const text = JSON.stringify(content);
    return text?.includes(started.id) && text.includes('Background process reached terminal status: completed.');
  }), 'The next turn must receive the completion notice');

  return {
    tool,
    promoted: { command: started.command, status: started.status },
    completed: { customType: notice[0].customType, status: completed.status, exitCode: completed.exitCode },
  };
}

const encode = value => JSON.stringify(value, null, 2) + '\n';

function check(expected, actual) {
  if (expected === actual) return;
  const left = expected.split('\n'), right = actual.split('\n');
  let line = 0;
  while (left[line] === right[line]) line++;
  throw Error(`contract.json:${line + 1} expected ${JSON.stringify(left[line] ?? '<EOF>')}, got ${JSON.stringify(right[line] ?? '<EOF>')}`);
}

try {
  const result = encode(await run(flag === '--daemon-cmd' ? realpathSync(daemon) : undefined));
  if (mode === 'record') {
    check(result, encode(await run()));
    mkdirSync(referenceDir, { recursive: true });
    writeFileSync(reference, result, { flag: 'wx' });
    console.log('bash-foreground-cap verified twice');
  } else {
    check(readFileSync(reference, 'utf8'), result);
    console.log('bash-foreground-cap matched');
  }
} catch (error) {
  console.error(`bash-foreground-cap: ${error.message}`);
  process.exitCode = 1;
}
