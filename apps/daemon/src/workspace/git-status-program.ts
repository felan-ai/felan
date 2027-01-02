export const GIT_REPLY_HEADER_BYTES = 64 * 1024;
export const GIT_BRANCH_HEAD = '# branch.head ';
export const GIT_NOT_WORK_TREE = /not a git repository|must be run in a work tree/i;
export const GIT_STATUS_ARGS = ['status', '--porcelain=v2', '-z', '--branch', '--find-renames',
  '--ignore-submodules=dirty', '--untracked-files=all', '--'] as const;

interface GitProgramPolicy { env: Readonly<Record<string, string>>; overrides: string[] }

const gitProgram = (policy: GitProgramPolicy) => `const policy = ${JSON.stringify(policy)};\n` + String.raw`
const { spawn } = require('node:child_process');
const { StringDecoder } = require('node:string_decoder');

// Some runtimes merge stdout and stderr. Send only the header and the selected stream to the runtime.
function send(fields, stdout = '') {
  const header = JSON.stringify(fields) + '\n';
  if (Buffer.byteLength(header) > ${GIT_REPLY_HEADER_BYTES}) throw new Error('Git metadata exceeds its limit');
  process.stdout.write(header);
  if (stdout) process.stdout.write(stdout);
}

class GitFailure extends Error {
  constructor(fields, stdout) {
    super();
    Object.assign(this, { fields, stdout });
  }
}

function run(cwd, args, { limit, partial = false, accept = 0, discovery = false, input = false, write = false }) {
  return new Promise((resolve, reject) => {
    const env = { ...process.env, ...policy.env, ...(write ? {} : policy.readEnv) };
    const child = spawn('git', args, { cwd, env, stdio: [input ? 'inherit' : 'ignore', 'pipe', 'pipe'], windowsHide: true });
    let spawnError;
    function capture(stream, remaining) {
      const chunks = [];
      let limited = false;
      stream.on('data', chunk => {
        const kept = Math.min(remaining, chunk.length);
        remaining -= kept;
        if (kept) chunks.push(chunk.subarray(0, kept));
        if (kept < chunk.length) limited = true;
      });
      return () => {
        const bytes = Buffer.concat(chunks);
        return { text: limited ? new StringDecoder('utf8').write(bytes) : bytes.toString('utf8'), limited };
      };
    }
    const out = capture(child.stdout, limit);
    const err = capture(child.stderr, ${GIT_REPLY_HEADER_BYTES});
    child.once('error', error => { spawnError = error; });
    child.once('close', (exitCode, signal) => {
      const { text: stdout, limited: truncated } = out();
      const stderr = err().text || spawnError?.message || '';
      const code = exitCode ?? 1;
      const killed = !!signal;
      const overLimit = Buffer.byteLength(stdout) > limit;
      const limited = truncated || overLimit;
      if (killed || (code !== 0 && code !== accept)) {
        if (discovery && !killed && code === 128 && ${GIT_NOT_WORK_TREE}.test(stderr)) reject(new GitFailure({ kind: 'plain' }));
        else reject(new GitFailure({ kind: 'git-error', code, killed }, (stderr.trim() || stdout).slice(0, 4096)));
      } else if (limited && !partial) {
        reject(new GitFailure({ kind: 'capacity' }));
      } else {
        const body = overLimit ? new StringDecoder('utf8').write(Buffer.from(stdout).subarray(0, limit)) : stdout;
        resolve({ stdout: body, truncated: limited });
      }
    });
  });
}
function fail(error) {
  if (error instanceof GitFailure) send(error.fields, error.stdout);
  else process.exitCode = 1;
}`;

export function gitCommandProgram(policy: GitProgramPolicy & { readEnv: Readonly<Record<string, string>> }) {
  return gitProgram(policy) + String.raw`
async function main() {
  if (policy.overrides.some(key => process.env[key])) return send({ kind: 'override' });
  const [, options, ...args] = process.argv.slice(1);
  const { stdout, truncated } = await run(process.cwd(), args, JSON.parse(options));
  send({ kind: 'output', truncated }, stdout);
}
void main().catch(fail);`;
}

export function gitStatusProgram(policy: GitProgramPolicy & { args: string[]; limit: number }) {
  const config = { ...policy, statusArgs: GIT_STATUS_ARGS, branchHead: GIT_BRANCH_HEAD };
  return gitProgram(config) + String.raw`
const { realpathSync, statSync } = require('node:fs');
const p = require('node:path');
const [, folder, mode] = process.argv.slice(1);
const reused = mode === 'reused';
const status = (cwd, args, options) => run(cwd, [...policy.args, ...args], { limit: policy.limit, ...options });

const line = stdout => stdout.endsWith('\n') ? stdout.slice(0, -1) : stdout;
function branchHead(stdout) {
  for (let start = 0; start < stdout.length;) {
    const end = stdout.indexOf('\0', start);
    if (end < 0) return;
    if (stdout.startsWith(policy.branchHead, start)) return stdout.slice(start + policy.branchHead.length, end);
    start = end + 1;
  }
}

async function pushRemote(root, branch) {
  const remotes = line((await status(root, ['remote'])).stdout).split('\n').filter(Boolean);
  if (!remotes.length) return;
  const get = async key => line((await status(root, ['config', '--get', key], { accept: 1 })).stdout);
  const configured = (branch && await get('branch.' + branch + '.pushRemote')) || await get('remote.pushDefault')
    || (branch && await get('branch.' + branch + '.remote'));
  if (configured && configured !== '.') return remotes.includes(configured) ? configured : undefined;
  if (remotes.includes('origin')) return 'origin';
  if (remotes.length === 1) return remotes[0];
}

async function main() {
  if (policy.overrides.some(key => process.env[key])) return send({ kind: 'override' });
  try {
    const canonical = realpathSync.native(folder);
    if (!statSync(canonical).isDirectory()) return send({ kind: 'missing' });
    if (p.relative(folder, canonical)) return send({ kind: 'changed' });
  } catch (error) {
    if (['ENOENT', 'ENOTDIR', 'ENAMETOOLONG', 'ELOOP'].includes(error.code)) return send({ kind: 'missing' });
    throw error;
  }
  const location = line((await status(folder, ['rev-parse', ...(reused ? ['--show-prefix'] : []), '--show-toplevel'], { discovery: true })).stdout);
  const split = reused ? location.indexOf('\n') : -1;
  if (reused && split < 0) return send({ kind: 'unidentified' });
  const nativeLine = value => process.platform === 'win32' ? value.replace(/\r$/, '') : value;
  const root = nativeLine(location.slice(split + 1));
  const relative = p.isAbsolute(root) && p.relative(root, folder);
  if (relative === false || p.isAbsolute(relative) || relative === '..' || relative.startsWith('..' + p.sep)) {
    return send({ kind: reused ? 'changed' : 'plain' });
  }
  if (mode === 'selected' && relative) return send({ kind: 'plain' });
  const prefix = relative.split(p.sep).join('/');
  if ((split >= 0 && nativeLine(location.slice(0, split)) !== (prefix ? prefix + '/' : '')) || p.relative(root, realpathSync.native(root))) {
    return send({ kind: 'changed' });
  }
  const { stdout, truncated } = await status(root, policy.statusArgs, { partial: true });
  const head = branchHead(stdout);
  const remote = await pushRemote(root, head === '(detached)' ? undefined : head);
  send({ kind: 'status', prefix, remote, truncated }, stdout);
}

void main().catch(fail);`;
}
