export const GIT_STATUS_HEADER_BYTES = 64 * 1024;
export const GIT_BRANCH_HEAD = '# branch.head ';
export const GIT_NOT_WORK_TREE = /not a git repository|must be run in a work tree/i;
export const GIT_STATUS_ARGS = ['status', '--porcelain=v2', '-z', '--branch', '--find-renames',
  '--ignore-submodules=dirty', '--untracked-files=all', '--'] as const;

export function gitStatusProgram(policy: { args: string[]; env: Readonly<Record<string, string>>; overrides: string[]; limit: number }) {
  const config = { ...policy, statusArgs: GIT_STATUS_ARGS, branchHead: GIT_BRANCH_HEAD, headerBytes: GIT_STATUS_HEADER_BYTES };
  return `const policy = ${JSON.stringify(config)};\nconst notWorkTree = ${GIT_NOT_WORK_TREE};\n` + String.raw`
const { spawn } = require('node:child_process');
const { realpathSync, statSync } = require('node:fs');
const p = require('node:path');
const { StringDecoder } = require('node:string_decoder');
const [, folder, mode] = process.argv.slice(1);
const reused = mode === 'reused';
const env = { ...process.env, ...policy.env };

// Keep the NUL-delimited status body out of JSON so escaping cannot expand it past the capture limit.
function send(fields, stdout = '') {
  const header = JSON.stringify(fields) + '\n';
  if (Buffer.byteLength(header) > policy.headerBytes) throw new Error('Git status metadata exceeds its limit');
  process.stdout.write(header);
  if (stdout) process.stdout.write(stdout);
}

class GitFailure extends Error {
  constructor(fields, stdout) {
    super();
    Object.assign(this, { fields, stdout });
  }
}

function run(cwd, args, { partial = false, accept = 0, discovery = false } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn('git', [...policy.args, ...args], { cwd, env, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
    let remaining = policy.limit;
    let truncated = false;
    let spawnError;
    const out = [], err = [];
    const capture = (stream, chunks) => stream.on('data', chunk => {
      const kept = Math.min(remaining, chunk.length);
      remaining -= kept;
      if (kept) chunks.push(chunk.subarray(0, kept));
      if (kept < chunk.length) truncated = true;
    });
    capture(child.stdout, out);
    capture(child.stderr, err);
    child.once('error', error => { spawnError = error; });
    child.once('close', (exitCode, signal) => {
      const decode = chunks => {
        const bytes = Buffer.concat(chunks);
        return truncated ? new StringDecoder('utf8').write(bytes) : bytes.toString('utf8');
      };
      const stdout = decode(out);
      const stderr = decode(err) || spawnError?.message || '';
      const code = exitCode ?? 1;
      const killed = !!signal;
      const overLimit = Buffer.byteLength(stdout) > policy.limit;
      const limited = truncated || overLimit;
      if (!killed && limited && !partial) reject(new GitFailure({ kind: 'capacity' }));
      else if (killed || (code !== 0 && code !== accept)) {
        if (discovery && !killed && code === 128 && notWorkTree.test(stderr)) reject(new GitFailure({ kind: 'plain' }));
        else reject(new GitFailure({ kind: 'git-error', code, killed }, stderr.trim() || stdout));
      } else {
        const body = overLimit ? new StringDecoder('utf8').write(Buffer.from(stdout).subarray(0, policy.limit)) : stdout;
        resolve({ stdout: body, truncated: limited });
      }
    });
  });
}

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
  const remotes = line((await run(root, ['remote'])).stdout).split('\n').filter(Boolean);
  if (!remotes.length) return;
  const get = async key => line((await run(root, ['config', '--get', key], { accept: 1 })).stdout);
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
  const location = line((await run(folder, ['rev-parse', ...(reused ? ['--show-prefix'] : []), '--show-toplevel'], { discovery: true })).stdout);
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
  const { stdout, truncated } = await run(root, policy.statusArgs, { partial: true });
  const head = branchHead(stdout);
  const remote = await pushRemote(root, head === '(detached)' ? undefined : head);
  send({ kind: 'status', prefix, remote, truncated }, stdout);
}

void main().catch(error => {
  if (error instanceof GitFailure) send(error.fields, error.stdout);
  else process.exitCode = 1;
});`;
}
