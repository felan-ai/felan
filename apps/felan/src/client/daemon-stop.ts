import { setTimeout as delay } from 'node:timers/promises';
import { connectLocalIpc } from '@felan-ai/daemon/client';
import type { SessionClient } from './client.js';
import { formatHostBlocked, type DaemonRecovery } from './daemon-blocked.js';

/** Covers the daemon's settlement deadline plus release. */
const STOP_DEADLINE_MS = 65_000;
/** Covers the daemon's default 180-second wait for every run to reach the end of its step. */
const HOLD_RESPONSE_MS = 190_000;

type ControlResponse = Awaited<ReturnType<SessionClient['control']>>;

/**
 * Asks the daemon to restart without interrupting work unless `force` is set. A daemon that holds runs pauses each one at the end
 * of its current step and the next daemon continues it; once held, a drain stops it at once. Other daemons drain as before.
 * `status` is a `host.status` the caller already read; `onHold` runs before the hold, which can take minutes while a long step finishes.
 */
export async function requestDaemonRestart(client: SessionClient, force: boolean, options: { status?: ControlResponse; onHold?(): void } = {}): Promise<ControlResponse> {
  if (force) return client.control('host.restart', 'force');
  const status = options.status ?? await client.control('host.status');
  if (!status.holdsRuns || !status.stopModes?.includes('hold')) return client.control('host.restart', 'drain');
  options.onHold?.();
  const held = await client.control('host.restart', 'hold', HOLD_RESPONSE_MS).catch(() => holdOutcome(client));
  return held.outcome === 'accepted' ? client.control('host.restart', 'drain') : held;
}

/**
 * Reads a hold's outcome from the host status when its answer never arrived. Daemons before 0.8.15 close a control socket two
 * seconds after it connects and go on waiting for the steps to end, so the hold takes effect with nobody left to stop the daemon.
 */
async function holdOutcome(client: SessionClient): Promise<ControlResponse> {
  const deadline = performance.now() + HOLD_RESPONSE_MS;
  for (;;) {
    const status = await client.control('host.status');
    if (status.held) return status;
    if (status.state !== 'draining' || performance.now() >= deadline) return { ...status, outcome: 'rejected',
      error: { code: 'hold_cancelled', message: 'The daemon stopped waiting before every run reached the end of its step.', retryable: true } };
    await delay(250);
  }
}

/** Explains a hold the daemon refused or cancelled; nothing was interrupted, so the remedy is to retry or force. */
export function holdRefusal(response: ControlResponse, recovery: DaemonRecovery): string | undefined {
  if (response.error?.code !== 'busy' && response.error?.code !== 'hold_cancelled') return undefined;
  const force = recovery.client === 'cli' ? 'felan daemon restart --force' : '/restart force';
  return `The daemon could not pause its runs for a restart: ${response.error.message} Nothing was interrupted. Retry later, or use ${force} to interrupt running work.`;
}

/** Waits after an accepted stop or restart; a daemon back in `ready` abandoned a drain because work is still active. */
export async function waitForDaemonStop(client: SessionClient, signal?: AbortSignal, recovery: DaemonRecovery = { client: 'cli' }): Promise<void> {
  const deadline = performance.now() + STOP_DEADLINE_MS;
  while (performance.now() < deadline) {
    signal?.throwIfAborted();
    let status: Awaited<ReturnType<SessionClient['control']>> | undefined;
    try { status = await client.control('host.status'); }
    catch {
      try { const socket = await connectLocalIpc(client.target); socket.destroy(); }
      catch (probe) { if (['ENOENT', 'stale_endpoint', 'unavailable'].includes((probe as { code?: string }).code ?? '')) return; throw probe; }
    }
    if (status?.state === 'blocked') throw new Error(formatHostBlocked(status.blocked, recovery));
    if (status?.state === 'ready') throw new Error('Daemon shutdown failed: the daemon kept running because work is still active. Use force to interrupt it.');
    if (status?.state === 'stopped') return;
    await delay(25, undefined, signal ? { signal } : undefined);
  }
  throw new Error('Daemon shutdown did not finish before the deadline; inspect status.');
}
