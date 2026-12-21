import { resolve } from 'node:path';
import { VOICE_INTERACTION_KINDS } from '@felan-ai/voice-app/bootstrap';
import { connectVoiceApp, ensureVoiceApp, VOICE_BUILD, type RemoteVoiceEngine } from '@felan-ai/voice-app/client';
import { createDaemonClient } from '../acp/daemon-session.js';
import { clientConfigurationRoot, getClientAgentDir } from '../client-application.js';
import type { SessionClient } from '../client/client.js';
import { uiText } from '../client/ui.js';
import { resolveInstalledVoiceHostEntrypoint } from '../voice-entrypoint.js';

const SIGNALS = ['SIGINT', 'SIGTERM'] as const;

export interface RunVoiceOptions {
  readonly agentDir?: string;
  readonly daemonRuntime?: string;
  readonly background?: boolean;
  readonly call?: boolean;
  readonly focus?: string;
  readonly writeError?: (line: string) => void;
  readonly signalSource?: {
    on(signal: typeof SIGNALS[number], listener: () => void): unknown;
    off(signal: typeof SIGNALS[number], listener: () => void): unknown;
  };
}

export async function connectVoiceDaemon(options: Pick<RunVoiceOptions, 'agentDir' | 'daemonRuntime'>, signal: AbortSignal): Promise<void> {
  let client: SessionClient | undefined = await createDaemonClient(options, 'headless', [...VOICE_INTERACTION_KINDS]);
  const close = () => { const active = client; client = undefined; active?.close(); };
  signal.addEventListener('abort', close, { once: true });
  try {
    signal.throwIfAborted();
    const active = client!;
    await active.connect().catch(error => { signal.throwIfAborted(); throw error; });
    signal.throwIfAborted();
    if (!active.capabilities?.operations.includes('host.voice.connect')) throw new Error('This Felan daemon has no voice support. Update Felan.');
  } finally { signal.removeEventListener('abort', close); close(); }
}

export async function startVoiceApp(options: Pick<RunVoiceOptions, 'agentDir' | 'daemonRuntime'>, signal: AbortSignal): Promise<{
  engine: RemoteVoiceEngine; alreadyRunning: boolean;
}> {
  await connectVoiceDaemon(options, signal);
  signal.throwIfAborted();
  const agentDir = clientConfigurationRoot(options);
  let existing: RemoteVoiceEngine | undefined;
  try { existing = await connectVoiceApp({ agentDir, replaceStale: false }); }
  catch (error) { signal.throwIfAborted(); throw error; }
  const alreadyRunning = !!existing && (existing.status().phase !== 'off' || existing.protocol === 2 && existing.build === VOICE_BUILD);
  await existing?.close();
  signal.throwIfAborted();
  let engine: RemoteVoiceEngine;
  try {
    engine = await ensureVoiceApp({ agentDir, entrypoint: resolveInstalledVoiceHostEntrypoint(),
      ...(options.daemonRuntime ? { args: ['--daemon-runtime', resolve(options.daemonRuntime)] } : {}) });
  } catch (error) { signal.throwIfAborted(); throw error; }
  if (signal.aborted) { await engine.close(); signal.throwIfAborted(); }
  return { engine, alreadyRunning };
}

export async function runVoice(options: RunVoiceOptions): Promise<number> {
  const agentDir = options.agentDir ?? getClientAgentDir();
  const daemonTarget = { agentDir, ...(options.daemonRuntime ? { daemonRuntime: options.daemonRuntime } : {}) };
  const controlTarget = { agentDir: clientConfigurationRoot(daemonTarget) };
  const signalSource = options.signalSource ?? process;
  const writeError = options.writeError ?? (line => process.stderr.write(`${line}\n`));
  const log = (line: string) => writeError(uiText(line).replace(/\s+/gu, ' ').trim());
  const lifetime = new AbortController();
  const { signal } = lifetime;
  let remote: RemoteVoiceEngine | undefined;

  const stop = () => lifetime.abort();
  for (const name of SIGNALS) signalSource.on(name, stop);

  try {
    try {
      const { engine: handle } = await startVoiceApp(daemonTarget, signal);
      remote = handle;
      signal.throwIfAborted();
      const start = () => {
        if (options.focus !== undefined) handle.dispatch({ type: 'focus', session: options.focus });
        if (options.call) handle.dispatch({ type: 'call.start' });
      };
      if (options.background) {
        start();
        remote = undefined;
        await handle.close();
        return 0;
      }
      void handle.lost.then(() => {
        if (signal.aborted) return;
        log('The voice engine stopped.');
        stop();
      });
      const { runVoiceTerminal } = await import('./terminal/index.js');
      await runVoiceTerminal(handle, signal, start, controlTarget);
      return 0;
    } finally {
      lifetime.abort();
      await remote?.close();
    }
  } catch (error) {
    if (signal.aborted && error === signal.reason) return 0;
    log(error instanceof Error ? error.message : String(error));
    return 1;
  } finally {
    for (const name of SIGNALS) signalSource.off(name, stop);
  }
}
