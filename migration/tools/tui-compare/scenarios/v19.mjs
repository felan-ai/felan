import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, lstatSync, readFileSync, realpathSync, renameSync, writeFileSync } from 'node:fs';
import { createConnection, createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs, promisify } from 'node:util';

export const original = [];
export const k4 = [];
export const full = [];
export default original;

const exec = promisify(execFile);
export const names = ['empty-editor', 'draft', 'ordinary-dialog', 'exit-while-waiting'];
const waiting = 'The daemon now runs the installed build.';
const draft = 'Keep this unsent migration draft.';
const transcript = 'It was blue.';

export function patchProviderIdentity(bytes) {
  const identity = Buffer.from('felan-daemon-bin/platform/v1');
  const replacement = Buffer.from('felan-daemon-bin/platform/v0');
  let count = 0, offset = 0;
  while ((offset = bytes.indexOf(identity, offset)) >= 0) {
    replacement.copy(bytes, offset);
    offset += identity.length;
    count++;
  }
  assert(count > 0, 'No packaged provider identity found. Supply --client-old instead.');
  return count;
}

export function hasInstalledImage(listing, path, inode) {
  return listing.split('\nf').some(entry => {
    const fields = entry.split('\n');
    return fields.includes(`i${inode}`) && fields.includes(`n${path}`);
  });
}

function replaceFile(path, contents) {
  const temporary = `${path}.replacement`;
  writeFileSync(temporary, contents, { flag: 'wx', mode: lstatSync(path).mode & 0o777 });
  renameSync(temporary, path);
}

function intercept(endpoint, path) {
  const sockets = new Set(), connections = [];
  const server = createServer(front => {
    const back = createConnection(endpoint), row = { requests: [], responses: [] };
    connections.push(row);
    sockets.add(front).add(back);
    for (const socket of [front, back]) {
      socket.on('error', error => { row.error = error.message; front.destroy(); back.destroy(); });
      socket.on('close', () => sockets.delete(socket));
    }
    front.on('close', () => back.destroy());
    back.on('close', () => front.end());
    const record = (socket, destination, rows) => {
      let pending = '';
      socket.setEncoding('utf8');
      socket.on('data', chunk => {
        destination.write(chunk);
        pending += chunk;
        let end;
        while ((end = pending.indexOf('\n')) >= 0) {
          rows.push(JSON.parse(pending.slice(0, end)));
          pending = pending.slice(end + 1);
        }
      });
    };
    record(front, back, row.requests);
    record(back, front, row.responses);
  });
  return {
    connections,
    async listen() {
      await new Promise((accept, reject) => { server.once('error', reject); server.listen(path, accept); });
    },
    async close() {
      for (const socket of sockets) socket.destroy();
      if (server.listening) await new Promise(accept => server.close(accept));
    },
  };
}

function accepted(row, op) {
  const request = row.requests.find(frame => frame.op === op);
  return request && row.responses.find(frame => frame.re === request.id && frame.outcome === 'accepted');
}

function daemonHello(endpoint, request) {
  return new Promise((accept, reject) => {
    const socket = createConnection(endpoint);
    let pending = '';
    const finish = (error, value) => { socket.destroy(); if (error) reject(error); else accept(value); };
    socket.setEncoding('utf8');
    socket.setTimeout(15000, () => finish(Error('Daemon hello timed out')));
    socket.once('error', error => finish(error));
    socket.once('connect', () => socket.write(`${JSON.stringify(request)}\n`));
    socket.on('data', chunk => {
      pending += chunk;
      let end;
      while ((end = pending.indexOf('\n')) >= 0) {
        const frame = JSON.parse(pending.slice(0, end)); pending = pending.slice(end + 1);
        if (frame.re === request.id) finish(frame.outcome === 'accepted' ? null : Error(JSON.stringify(frame)), frame.result);
      }
    });
  });
}

async function capture(name, binary, installedBinary, tools, patchOld = false) {
  const { fixture, hostConfig, reserve, roots, stage } = tools;
  const build = stage(binary);
  let saved;
  try { saved = reserve(roots[0]); }
  catch (error) { build.remove(); throw error; }
  let side, gate, launched = false, mux;
  const processes = async () => {
    const output = (await exec('/bin/ps', ['-axww', '-o', 'pid=,command='])).stdout;
    return output.split('\n').flatMap(line => {
      const match = /^\s*(\d+)\s+(.*)$/u.exec(line);
      return match && (match[2].includes(saved.directory) || match[2].includes(build.directory))
        && Number(match[1]) !== process.pid ? [Number(match[1])] : [];
    });
  };
  async function poll(probe, description, milliseconds = 30_000) {
    const deadline = performance.now() + milliseconds;
    do {
      tools.checkSignal();
      const value = await probe();
      if (value) return value;
      await delay(75);
    } while (performance.now() < deadline);
    const pane = mux ? await mux('capture-pane', '-p', '-t', 'stale:0.0').catch(() => '') : '';
    throw Error(`${description}\n${pane}\nTraffic: ${JSON.stringify(gate?.connections)}`);
  }
  try {
    side = await fixture(saved, binary ? 'rust' : 'ts', build, {
      legacy: { transcript: 'insights-blue' }, tools: { git: { script: 'exit 128' } },
      model: { settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false } } },
    }, binary ? 'self' : undefined, hostConfig(), binary ? 'rust' : 'ts');
    const endpoint = join(side.rt, 'runtime/ipc.sock'), gatePath = join(side.root, 'gate.sock');
    gate = intercept(endpoint, gatePath);
    await gate.listen();
    chmodSync(gatePath, 0o600);
    const namespaceId = `cli-${createHash('sha256').update(side.rt).digest('hex').slice(0, 32)}`;
    const target = { kind: 'isolated', directory: side.rt, namespaceId, storeRoots: [side.rt] };
    const run = async (command, args, env = side.env) => (await exec('/usr/bin/sandbox-exec',
      ['-f', side.profile, command, ...args], { cwd: side.workspace, env, timeout: 45_000, maxBuffer: 8 << 20 })).stdout;
    const command = (...args) => run(side.client[0], [...side.client.slice(1), ...args, '--daemon-runtime', side.rt]);
    const probe = path => run(path, ['--internal-client-build', JSON.stringify(target)]).then(JSON.parse);
    let oldBuild, installedBuild;
    if (binary) {
      const next = join(build.directory, 'client', 'next-felan');
      copyFileSync(installedBinary, next);
      const after = await probe(next);
      installedBuild = after;
      if (patchOld) {
        const bytes = readFileSync(build.rustClient);
        const count = patchProviderIdentity(bytes);
        // stage can hard-link the executable. Replace its inode before changing its signature or bytes.
        replaceFile(build.rustClient, bytes);
        await exec('/usr/bin/codesign', ['--force', '--sign', '-', build.rustClient]);
        const patched = await probe(build.rustClient);
        assert.equal(patched.daemonVersion, after.daemonVersion, 'The fixture patch changed the daemon version');
        assert.notEqual(patched.composition.providerDigest, after.composition.providerDigest,
          'The fixture patch did not change the reported provider digest');
        console.log(`PATCHED scratch old client provider identity: ${count} same-length byte replacements`);
      }
      const before = await probe(build.rustClient);
      oldBuild = before;
      assert(after.composition && before.composition, 'Both Rust builds must return InstalledClientBuild');
      assert.notDeepEqual([before.daemonVersion, before.composition.managerPackage, before.composition.managerVersion, before.composition.providerDigest],
        [after.daemonVersion, after.composition.managerPackage, after.composition.managerVersion, after.composition.providerDigest],
        'Rust client builds must differ in an identity field used by daemonMatchesInstalledBuild');
    }
    await command('daemon', 'start');
    launched = true;
    mux = (...args) => run(tools.tmux, ['-S', join(side.root, 'tmux.sock'), '-f', '/dev/null', ...args]);
    const pane = 'stale:0.0';
    const keys = (...tokens) => mux('send-keys', '-t', pane, '--', ...tokens);
    const type = text => mux('send-keys', '-t', pane, '-l', '--', text);
    const screen = () => mux('capture-pane', '-p', '-t', pane);
    const see = text => poll(async () => {
      const contents = await screen();
      if (contents.includes('Manage optional extensions') || contents.includes('Manage optional packages')) await keys('Escape');
      return contents.includes(text) && contents;
    }, `Missing ${JSON.stringify(text)}`);
    const clientEnv = { ...side.env, C7_ENDPOINT: endpoint, C7_GATE: gatePath };
    let argv;
    if (binary) {
      const library = join(side.root, 'redirect.dylib');
      await exec('/usr/bin/clang', ['-dynamiclib', '-std=c17', '-Wall', '-Wextra', '-Werror', '-O2',
        fileURLToPath(new URL('../../../cli-cases/restart/redirect.c', import.meta.url)), '-o', library]);
      const launcher = join(side.root, 'launch.mjs');
      writeFileSync(launcher, `import { spawn } from 'node:child_process';
const child = spawn(${JSON.stringify(build.rustClient)}, process.argv.slice(2), {
  env: { ...process.env, DYLD_INSERT_LIBRARIES: ${JSON.stringify(library)} }, stdio: 'inherit' });
child.once('error', error => { console.error(error); process.exitCode = 1; });
child.once('exit', (code, signal) => { if (signal) process.kill(process.pid, signal); else process.exitCode = code; });
`);
      argv = [build.node, launcher];
    } else {
      const hook = join(side.root, 'observe.mjs');
      const ipc = new URL(`file://${join(build.directory, 'apps/daemon/dist/daemon/ipc.js')}`).href;
      writeFileSync(hook, `import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
registerHooks({ load(url, context, next) {
  const result = next(url, context);
  if (url !== ${JSON.stringify(ipc)}) return result;
  const source = Buffer.from(result.source).toString();
  const old = 'const socket = await connectUnix(target.endpoint, target.uid);';
  assert.equal(source.split(old).length, 2, 'Unknown daemon IPC build');
  return { ...result, source: source.replace(old, 'const socket = await connectUnix(' + JSON.stringify(process.env.C7_GATE) + ', target.uid);') };
} });
`);
      clientEnv.NODE_OPTIONS = `--import=${hook}`;
      argv = [build.node, build.cli];
    }
    await mux('new-session', '-d', '-x', '260', '-y', '42', '-s', 'stale', '-c', side.workspace, '--', '/usr/bin/env', '-i',
      ...Object.entries(clientEnv).map(([key, value]) => `${key}=${value}`), ...argv, '--daemon-runtime', side.rt, '--session', 'insights-blue');
    await mux('set-window-option', '-t', 'stale', 'remain-on-exit', 'on');
    await see(transcript);
    const initial = await poll(() => gate.connections.find(row => accepted(row, 'attach')), 'Initial client did not attach');
    const initialSnapshot = accepted(initial, 'attach').result.snapshot;
    const identityFields = build => [build.daemonVersion, build.composition?.managerPackage, build.composition?.managerVersion, build.composition?.providerDigest];
    if (binary) assert.deepEqual(identityFields(accepted(initial, 'hello').result), identityFields(oldBuild), 'Initial daemon does not run the old fixture build');
    const hasDraft = name === 'draft' || name === 'exit-while-waiting';
    if (hasDraft) { await type(draft); await see(draft); }
    if (name === 'ordinary-dialog') { await type('/settings'); await keys('Enter'); await see('Ask User display'); }
    const inode = lstatSync(binary ? build.rustClient : join(build.directory, 'apps/felan/package.json')).ino;
    if (binary) renameSync(join(build.directory, 'client', 'next-felan'), build.rustClient);
    else {
      const manifest = join(build.directory, 'apps/felan/package.json');
      const packageJson = JSON.parse(readFileSync(manifest, 'utf8'));
      const version = /^(\d+)\.(\d+)\.(\d+)$/u.exec(packageJson.version);
      assert(version, 'The original fixture needs a stable package version');
      packageJson.version = `${version[1]}.${version[2]}.${Number(version[3]) + 1}`;
      replaceFile(manifest, `${JSON.stringify(packageJson, null, 2)}\n`);
    }
    assert.notEqual(lstatSync(binary ? build.rustClient : join(build.directory, 'apps/felan/package.json')).ino, inode,
      'The installed file must change, not the already-running process');
    await command('daemon', 'restart');
    const helloRequest = initial.requests.find(frame => frame.op === 'hello');
    const replacement = await daemonHello(endpoint, helloRequest);
    const newIdentity = replacement.identity;
    assert(newIdentity?.instanceId, JSON.stringify(replacement));
    const upgraded = row => accepted(row, 'hello')?.result.identity.instanceId === newIdentity.instanceId;
    const reconnected = await poll(() => gate.connections.find(upgraded), 'Old client did not reconnect to the installed daemon');
    if (binary) assert.deepEqual(identityFields(accepted(reconnected, 'hello').result), identityFields(installedBuild), 'Running daemon differs from the installed executable probe');
    let notice = null, keptDraft = null, dialog = null;
    if (name !== 'empty-editor') {
      const contents = await see(hasDraft ? waiting : 'Ask User display');
      // An overlay can cover the warning in the transcript. The open dialog itself must remain visible.
      if (hasDraft) notice = contents.split('\n').find(line => line.includes(waiting)).trim();
      const reconnects = gate.connections.filter(upgraded).length;
      const deadline = performance.now() + 1300;
      do {
        const held = await screen();
        assert.equal(gate.connections.filter(upgraded).length, reconnects, 'Client relaunched before the editor or dialog was cleared');
        if (hasDraft) assert(held.includes(draft), 'The draft was lost');
        else assert(held.includes('Ask User display'), 'The ordinary dialog closed during reconnect');
        await delay(75);
      } while (performance.now() < deadline);
      if (hasDraft) {
        keptDraft = contents.split('\n').find(line => line.includes(draft)).trim();
        if (name !== 'exit-while-waiting') await keys('C-a', 'C-k');
      } else {
        dialog = contents.split('\n').find(line => line.includes('Ask User display')).trim();
        await keys('Escape');
      }
    }
    if (name === 'exit-while-waiting') {
      const reconnects = gate.connections.filter(upgraded).length;
      const serverPid = Number((await mux('display-message', '-p', '#{pid}')).trim());
      await keys('C-c', 'C-c');
      await poll(async () => (await mux('display-message', '-p', '-t', pane, '#{pane_dead}')).trim() === '1',
        'The stale client did not exit on the user keypresses');
      const daemonListing = (await exec('/bin/ps', ['-axww', '-o', 'pid=,command='])).stdout;
      const daemonProcesses = daemonListing.split('\n').flatMap(line => {
        const match = /^\s*(\d+)\s+(.*)$/u.exec(line);
        return match && match[2].includes(side.rt)
          && (match[2].includes(' --internal-daemon ') || match[2].includes('/daemon-host.js ')) ? [Number(match[1])] : [];
      });
      assert.equal(daemonProcesses.length, 1, 'Expected one installed daemon process');
      const remaining = () => processes().then(pids => pids.filter(pid => pid !== serverPid && !daemonProcesses.includes(pid)));
      await poll(async () => (await remaining()).length === 0, 'The exited client left a child process');
      const deadline = performance.now() + 1300;
      do {
        assert.equal(gate.connections.filter(upgraded).length, reconnects, 'The retry relaunched an exited client');
        assert.deepEqual(await remaining(), [], 'The exited client left a process behind');
        await delay(75);
      } while (performance.now() < deadline);
      const status = await daemonHello(endpoint, helloRequest);
      assert.equal(status.identity.instanceId, newIdentity.instanceId, 'The client exit stopped or replaced the daemon');
      side.model.verify();
      return { notice, keptDraft, dialog, exitedByUser: true, clientProcesses: 0,
        retryConnections: gate.connections.filter(upgraded).length - reconnects,
        daemonUnchanged: true, modelRequests: side.requests.length };
    }
    const resumed = await poll(() => {
      const clients = gate.connections.filter(upgraded);
      return clients.length >= 2 && clients.at(-1).requests.some(frame => frame.op === 'attach' && frame.session === 'insights-blue')
        && accepted(clients.at(-1), 'attach') && clients.at(-1);
    }, 'The installed client did not relaunch and resume the session');
    const contents = await see(transcript);
    const finalSnapshot = accepted(resumed, 'attach').result.snapshot;
    const finalStatus = await daemonHello(endpoint, helloRequest);
    const lifecycle = gate.connections.flatMap(row => row.requests).filter(frame => ['host.restart', 'host.stop', 'host.start'].includes(frame.op));
    assert.equal(lifecycle.length, 0, 'Client-only relaunch sent daemon lifecycle controls');
    assert.equal(finalStatus.identity.instanceId, newIdentity.instanceId, 'Client-only relaunch replaced the installed daemon');
    assert.equal(finalSnapshot.cwd, initialSnapshot.cwd, 'Client-only relaunch changed the session cwd');
    const listing = (await exec('/bin/ps', ['-axww', '-o', 'pid=,command='])).stdout;
    const clientPath = binary ? build.rustClient : build.cli;
    const clients = listing.split('\n').flatMap(line => {
      const match = /^\s*(\d+)\s+(.*)$/u.exec(line);
      const executable = binary ? clientPath : build.node;
      return match && match[2].startsWith(`${executable} `) && match[2].includes(clientPath)
        && match[2].includes('--session insights-blue') ? [Number(match[1])] : [];
    });
    assert.equal(clients.length, 1, 'Expected one resumed installed client process');
    if (binary) {
      const images = (await exec('/usr/sbin/lsof', ['-a', '-p', String(clients[0]), '-d', 'txt', '-Ffin'])).stdout;
      const inode = lstatSync(build.rustClient).ino;
      assert(hasInstalledImage(images, build.rustClient, inode),
        `The resumed process is not running the installed executable inode ${inode} at ${build.rustClient}: ${images}`);
    }
    const environment = (await exec('/bin/ps', ['eww', '-p', String(clients[0]), '-o', 'command='])).stdout;
    const replacingIdentityPassed = /(?:^|\s)FELAN_RESTART_DAEMON=/u.test(environment);
    assert.equal(replacingIdentityPassed, false, 'Client-only relaunch passed FELAN_RESTART_DAEMON');
    assert(!contents.includes(draft), 'The cleared draft reappeared after relaunch');
    side.model.verify();
    return { notice, keptDraft, dialog, transcript: contents.split('\n').find(line => line.includes(transcript)).trim(),
      resumedSameSession: resumed.requests.some(frame => frame.op === 'attach' && frame.session === 'insights-blue'),
      resumedSameCwd: finalSnapshot.cwd === initialSnapshot.cwd, daemonUnchanged: finalStatus.identity.instanceId === newIdentity.instanceId,
      replacingIdentityPassed, clientLifecycleControls: lifecycle.length, modelRequests: side.requests.length };
  } finally {
    const failures = [];
    if (mux) await mux('kill-server').catch(error => failures.push(error.message));
    await gate?.close();
    if (launched && side) {
      await exec('/usr/bin/sandbox-exec', ['-f', side.profile, side.client[0], ...side.client.slice(1),
        'daemon', 'stop', '--force', '--daemon-runtime', side.rt], { cwd: side.workspace, env: side.env, timeout: 15_000 })
        .catch(error => failures.push(error.message));
    }
    side?.model.close();
    for (const pid of await processes()) { try { process.kill(pid, 'SIGKILL'); } catch (error) { if (error.code !== 'ESRCH') failures.push(error.message); } }
    for (let attempt = 0; attempt < 40 && (await processes()).length; attempt++) await delay(75);
    assert.deepEqual(await processes(), [], 'Refusing to delete a fixture with surviving processes');
    saved.remove();
    build.remove();
    assert.deepEqual(failures, [], 'Fixture shutdown failed');
  }
}

export async function main(args = process.argv.slice(2)) {
  const { values } = parseArgs({ args, options: {
    'client-old': { type: 'string' }, 'client-new': { type: 'string' }, scenario: { type: 'string', multiple: true },
    'original-only': { type: 'boolean' }, help: { type: 'boolean' },
  } });
  if (values.help) {
    console.log('FELAN_COMPARE_SLOT=7 node migration/tools/tui-compare/scenarios/v19.mjs --client-new /tmp/felan-rust-target/v19b/release/felan [--client-old /tmp/old/felan] [--scenario empty-editor|draft|ordinary-dialog|exit-while-waiting]');
    console.log('Without --client-old, the runner patches a packaged provider identity in a scratch executable at the same byte length and signs that copy ad hoc. It verifies both identities through the installed-build probe.');
    console.log('Use --original-only to check the original twice. References stay in memory. Requires Node 22, macOS, tmux and clang. No recordings are written.');
    return;
  }
  process.env.FELAN_COMPARE_SLOT ??= '7';
  assert.match(process.env.FELAN_COMPARE_SLOT, /^[1-9]$/u, 'This runner needs a comparison slot from 1 to 9');
  assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
  assert.equal(process.platform, 'darwin', 'This runner requires the macOS sandbox');
  const selected = values.scenario ?? names;
  assert(selected.length && selected.every(name => names.includes(name)), `Choose ${names.join(', ')}`);
  assert(values['original-only'] || values['client-new'], 'Provide --client-new or --original-only');
  assert(!values['original-only'] || (!values['client-old'] && !values['client-new']), '--original-only cannot take Rust client builds');
  const checkedBinary = path => {
    if (!path) return;
    const file = realpathSync(resolve(path));
    assert(lstatSync(file).isFile() && (lstatSync(file).mode & 0o111), `Not an executable: ${file}`);
    return file;
  };
  const old = checkedBinary(values['client-old']), next = checkedBinary(values['client-new']);
  const tools = await import('../fixture.mjs');
  let interrupted;
  const interrupt = signal => { interrupted = signal; };
  const handlers = ['SIGINT', 'SIGTERM'].map(signal => {
    const handler = () => interrupt(signal); process.on(signal, handler); return [signal, handler];
  });
  const context = { ...tools, tmux: process.env.FELAN_C7_TMUX ?? '/opt/homebrew/bin/tmux',
    checkSignal() { if (interrupted) throw Error(interrupted); } };
  try {
    for (const name of selected) {
      const reference = await capture(name, undefined, undefined, context);
      assert.deepEqual(await capture(name, undefined, undefined, context), reference, 'Original did not reproduce its own result');
      if (!values['original-only']) assert.deepEqual(await capture(name, old ?? next, next, context, !old), reference);
      console.log(`PASS ${name}: ${JSON.stringify(reference)}`);
    }
    console.log(`PASS ${selected.length} scenarios, ${selected.length * 2} original runs, ${values['original-only'] ? 0 : selected.length} Rust runs. No recordings written.`);
  } finally {
    for (const [signal, handler] of handlers) process.removeListener(signal, handler);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main().catch(error => { console.error(error.stack); process.exitCode = 1; });
}
