import { closeSync, constants, fstatSync, lstatSync, openSync, readSync } from 'node:fs';
import { isAbsolute, dirname, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { connectVoiceApp, isVoiceAppListening, terminateVoiceApp, VoiceProtocolMismatchError,
  voiceLogPath, VOICE_BUILD, type RemoteVoiceEngine } from '@felan-ai/voice-app/client';
import { uiText } from './client/ui.js';
import { suggestCommand, VOICE_COMMANDS } from './cli-command-suggestions.js';
import type { RunVoiceOptions } from './voice/main.js';

const usage = `Usage: felan voice [--background] [--call] [--focus <session-id>] [--daemon-runtime <dir>]
       felan voice status [--json] [--daemon-runtime <dir>]
       felan voice start|foreground|logs [--daemon-runtime <dir>]
       felan voice stop|restart [--force] [--daemon-runtime <dir>]`;
const clean = (line: string) => uiText(line).replace(/\s+/gu, ' ').trim();
const notRunning = 'Felan Voice is not running.';

interface VoiceArguments {
  action?: typeof VOICE_COMMANDS[number];
  background: boolean;
  call: boolean;
  focus?: string;
  daemonRuntime?: string;
  force: boolean;
  json: boolean;
  help: boolean;
}

function parseVoiceArguments(args: readonly string[]): VoiceArguments {
  const first = args[0];
  const action = first && !first.startsWith('-') ? first : undefined;
  if (action && !VOICE_COMMANDS.includes(action as typeof VOICE_COMMANDS[number])) {
    const suggestion = suggestCommand(action, VOICE_COMMANDS);
    throw new Error(`Unknown voice command: ${action}.${suggestion ? ` Did you mean: felan voice ${suggestion}?` : ''}\n${usage}`);
  }
  const options: VoiceArguments = { ...(action ? { action: action as typeof VOICE_COMMANDS[number] } : {}),
    background: false, call: false, force: false, json: false, help: false };
  const seen = new Set<string>();
  for (let index = action ? 1 : 0; index < args.length; index++) {
    const arg = args[index]!;
    if (seen.has(arg)) throw new Error(usage);
    seen.add(arg);
    if (arg === '--help' || arg === '-h') options.help = true;
    else if (arg === '--background') options.background = true;
    else if (arg === '--call') options.call = true;
    else if (arg === '--force') options.force = true;
    else if (arg === '--json') options.json = true;
    else if (arg === '--focus' || arg === '--daemon-runtime') {
      const value = args[++index];
      if (!value || value.startsWith('-') || value.includes('\0')) throw new Error(usage);
      if (arg === '--focus') options.focus = value;
      else { if (!isAbsolute(value)) throw new Error(usage); options.daemonRuntime = resolve(value); }
    } else throw new Error(usage);
  }
  if (options.force && action !== 'stop' && action !== 'restart') throw new Error('--force applies only to stop/restart.');
  if (options.json && action !== 'status') throw new Error('--json applies only to status.');
  if (action && (options.call || options.focus !== undefined)) throw new Error('--call and --focus apply only without a subcommand.');
  if (action && options.background) throw new Error('--background applies only without a subcommand.');
  return options;
}

export async function runVoiceCommand(args: readonly string[], io: { writeOutput(line: string): void; writeError(line: string): void }, dependencies: {
  launchVoice?: (options: RunVoiceOptions) => Promise<number>;
  foreground?: (args: readonly string[]) => Promise<number>;
} = {}): Promise<number> {
  let options: VoiceArguments;
  try { options = parseVoiceArguments(args); }
  catch (error) { io.writeError((error as Error).message); return 1; }
  if (options.help) { io.writeOutput(usage); return 0; }
  if (!options.action) return (dependencies.launchVoice ?? (await import('./voice/main.js')).runVoice)({ background: options.background, call: options.call,
    ...(options.focus === undefined ? {} : { focus: options.focus }),
    ...(options.daemonRuntime ? { daemonRuntime: options.daemonRuntime } : {}), writeError: io.writeError });

  const { action, force, json, daemonRuntime } = options;
  const { clientConfigurationRoot, getClientAgentDir } = await import('./client-application.js');
  const target = { agentDir: getClientAgentDir(), ...(daemonRuntime ? { daemonRuntime } : {}) };
  const agentDir = clientConfigurationRoot(target);
  const hostArgs = ['--agent-dir', target.agentDir, ...(daemonRuntime ? ['--daemon-runtime', daemonRuntime] : [])];
  const lifetime = new AbortController();
  const { signal } = lifetime;
  const interrupt = () => lifetime.abort();
  let remote: RemoteVoiceEngine | undefined;
  const connect = () => connectVoiceApp({ agentDir, replaceStale: false });
  const start = async () => {
    const { startVoiceApp } = await import('./voice/main.js');
    const started = await startVoiceApp(target, signal);
    remote = started.engine;
    return started.alreadyRunning;
  };
  const waitForStop = async () => {
    const deadline = performance.now() + 10_000;
    while (await isVoiceAppListening(agentDir)) {
      signal.throwIfAborted();
      if (performance.now() >= deadline) throw new Error('Felan Voice did not stop within 10 seconds. Run felan voice stop --force.');
      await delay(50, undefined, { signal });
    }
    signal.throwIfAborted();
  };
  const stop = async () => {
    let failed = false;
    try { remote ??= await connect(); }
    catch (error) {
      signal.throwIfAborted();
      if (!force && error instanceof VoiceProtocolMismatchError) throw error;
      failed = true;
    }
    signal.throwIfAborted();
    if (remote) {
      const active = remote;
      remote = undefined;
      active.dispatch({ type: 'shutdown' });
      try { await active.close(); await waitForStop(); return true; }
      catch (error) { if (!force || signal.aborted) throw error; failed = true; }
    }
    if (force || failed) {
      signal.throwIfAborted();
      if (process.platform === 'win32') {
        if (await isVoiceAppListening(agentDir)) throw new Error('Voice lock PID fallback is available only on POSIX.');
        return false;
      }
      const pid = terminateVoiceApp(agentDir);
      if (pid !== undefined) { await waitForStop(); return true; }
      if (await isVoiceAppListening(agentDir)) throw new Error('Felan Voice is listening but has no owned control lock. Cannot signal it.');
    }
    return false;
  };
  process.on('SIGINT', interrupt);
  process.on('SIGTERM', interrupt);
  try {
    if (action === 'logs') { for (const line of readVoiceLog(agentDir)) io.writeOutput(line); return 0; }
    if (action === 'status') {
      const report = (running: boolean, fields: Record<string, unknown> = {}) => io.writeOutput(JSON.stringify({ running, ...fields, clientBuild: VOICE_BUILD }));
      try { remote = await connect(); }
      catch (error) {
        let running = error instanceof VoiceProtocolMismatchError;
        if (!running) {
          try { running = await isVoiceAppListening(agentDir); }
          catch { /* Status still reports a record when endpoint ownership checks fail. */ }
        }
        if (json) report(running, running ? { compatible: false,
          ...(error instanceof VoiceProtocolMismatchError && error.supported.length === 1 ? { protocol: error.supported[0] } : {}) } : {});
        else io.writeOutput(clean(error instanceof Error ? error.message : String(error)));
        return 0;
      }
      if (!remote) { if (json) report(false); else io.writeOutput(notRunning); return 0; }
      const status = remote.status();
      if (json) report(true, { version: remote.version, build: remote.build, protocol: remote.protocol, compatible: true, phase: status.phase, mode: status.mode });
      else {
        io.writeOutput(`Felan Voice ${clean(remote.version ?? 'unknown')}: ${status.phase} (${status.mode}).`);
        io.writeOutput(`Build: ${clean(remote.build ?? 'unknown')}; protocol: ${remote.protocol}; focus: ${clean(status.focus ?? 'none')}.`);
        if (remote.build !== VOICE_BUILD) io.writeOutput('This install has a different voice build; restart to apply the new build. Run felan voice restart.');
        else io.writeOutput('The voice build matches this install.');
        if (status.notice) io.writeOutput(clean(status.notice));
        if (status.error) io.writeOutput(clean(status.error));
      }
      return 0;
    }
    if (action === 'foreground') {
      const { connectVoiceDaemon } = await import('./voice/main.js');
      await connectVoiceDaemon(target, signal);
      signal.throwIfAborted();
      return await (dependencies.foreground ?? (await import('./voice-host.js')).runVoiceHost)(hostArgs);
    }
    if (action === 'start') {
      io.writeOutput(await start() ? 'Felan Voice is already running.' : 'Felan Voice started.');
      return 0;
    }
    if (action === 'restart' && !force) {
      try { remote = await connect(); }
      catch (error) { signal.throwIfAborted(); if (error instanceof VoiceProtocolMismatchError) throw error; }
      signal.throwIfAborted();
      if (remote && remote.status().phase !== 'off') {
        io.writeOutput('Waiting for the call to end…');
        await waitForCallEnd(remote, signal);
      }
    }
    const stopped = await stop();
    if (action === 'restart') { await start(); io.writeOutput('Felan Voice restarted.'); }
    else io.writeOutput(stopped ? 'Felan Voice stopped.' : notRunning);
    return 0;
  } catch (error) {
    if (signal.aborted) return 0;
    io.writeError(clean(error instanceof Error ? error.message : String(error)));
    return action === 'status' ? 0 : 1;
  } finally {
    try { await remote?.close(); }
    finally { process.off('SIGINT', interrupt); process.off('SIGTERM', interrupt); }
  }
}

async function waitForCallEnd(remote: RemoteVoiceEngine, signal: AbortSignal): Promise<void> {
  signal.throwIfAborted();
  if (remote.status().phase === 'off') return;
  let unsubscribe = () => {};
  let abort = () => {};
  try {
    await new Promise<void>((resolve, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener('abort', abort, { once: true });
      unsubscribe = remote.onStatus(status => { if (status.phase === 'off') resolve(); });
      void remote.lost.then(resolve);
      if (remote.status().phase === 'off') resolve();
    });
  } finally { unsubscribe(); signal.removeEventListener('abort', abort); }
}

function readVoiceLog(agentDir: string): string[] {
  const path = voiceLogPath(agentDir);
  const uid = process.geteuid?.();
  try {
    const directory = lstatSync(dirname(path));
    if (!directory.isDirectory() || (uid !== undefined && (directory.uid !== uid || (directory.mode & 0o022) !== 0))) {
      throw new Error('Voice log directory must be owned and not writable by other users.');
    }
    const stat = lstatSync(path);
    if (!stat.isFile() || stat.nlink !== 1 || (uid !== undefined && stat.uid !== uid)) throw new Error('Voice log must be an owned regular file with one link.');
    const file = openSync(path, constants.O_RDONLY | (process.platform === 'win32' ? 0 : constants.O_NOFOLLOW | constants.O_NONBLOCK));
    try {
      const opened = fstatSync(file);
      if (!opened.isFile() || opened.nlink !== 1 || (uid !== undefined && opened.uid !== uid)) throw new Error('Voice log must be an owned regular file with one link.');
      let position = opened.size;
      let lines = 0;
      const chunks: Buffer[] = [];
      while (position > 0 && lines <= 200) {
        const chunk = Buffer.alloc(Math.min(position, 16_384));
        position -= chunk.length;
        const bytes = readSync(file, chunk, 0, chunk.length, position);
        const read = chunk.subarray(0, bytes);
        chunks.unshift(read);
        for (const byte of read) if (byte === 10) lines++;
      }
      const text = Buffer.concat(chunks).toString('utf8');
      if (!text) return [];
      return text.replace(/\n$/u, '').split('\n').slice(-200);
    } finally { closeSync(file); }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return ['No voice log yet.'];
    throw error;
  }
}
