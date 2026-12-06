import { spawn } from 'node:child_process';
import { once } from 'node:events';

const child = spawn(process.execPath, ['-e', `process.stdin.resume(); process.stdout.write('ready\\n');`], {
  stdio: ['pipe', 'pipe', 'inherit'],
});
const exited = once(child, 'exit');
process.on('SIGTERM', () => void exited.then(([, signal]) => {
  process.stderr.write(`descendant: ${signal}\n`, () => process.exit(0));
}));
await once(child.stdout, 'data');
process.stdout.write('{"event":"init","init":{"agent":"felan"}}\n');
await exited;
