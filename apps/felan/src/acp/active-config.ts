import type { SessionSnapshot } from '@felan-ai/session-protocol';
import type { SessionClient } from '../client/client.js';
import { accepted } from './daemon-session.js';
import type { AcpProtocolUpdates } from './protocol-updates.js';
import { parseConfigChange, sessionConfig, sessionMode, type AcpMode } from './session-config.js';

export class AcpActiveConfig {
  autoApprove = false;
  readonly initial: ReturnType<typeof sessionConfig>;
  #mode: AcpMode;
  #fingerprint: string;
  #work = Promise.resolve();

  constructor(snapshot: SessionSnapshot, private readonly updates: AcpProtocolUpdates) {
    this.#mode = sessionMode(snapshot, this.autoApprove);
    this.initial = sessionConfig(snapshot, this.#mode);
    this.#fingerprint = JSON.stringify(this.initial.configOptions);
  }

  observe(snapshot: SessionSnapshot): void {
    const mode = sessionMode(snapshot, this.autoApprove);
    const { configOptions } = sessionConfig(snapshot, mode);
    const fingerprint = JSON.stringify(configOptions);
    if (fingerprint !== this.#fingerprint) {
      this.#fingerprint = fingerprint;
      this.updates.send({ sessionUpdate: 'config_option_update', configOptions });
    }
    if (mode !== this.#mode) {
      this.#mode = mode;
      this.updates.send({ sessionUpdate: 'current_mode_update', currentModeId: mode });
    }
  }

  change(daemon: SessionClient, signal: AbortSignal, id: string, value: string | boolean, observe: () => void) {
    const sessionId = this.updates.sessionId;
    const work = this.#work.then(async () => {
      const current = () => liveSnapshot(daemon, sessionId);
      signal.throwIfAborted();
      const snapshot = current();
      if (!snapshot) throw new Error('Session attachment is unavailable');
      const change = parseConfigChange(snapshot, id, value);
      const target = { session: sessionId };
      let actual = snapshot;
      if (change.kind === 'mode') {
        if (change.mode === 'ask' && snapshot.policy.effective === 'host-default') {
          accepted(await daemon.tightenPolicy(sessionId));
          actual = await waitForConfig(daemon, signal, current, next => next.policy.effective === 'acp-strict');
        }
        this.autoApprove = change.mode === 'auto';
      } else if (change.kind === 'model') {
        accepted(await daemon.request('set_model', { provider: change.provider, id: change.id }, target));
        actual = await waitForConfig(daemon, signal, current, next => next.model.provider === change.provider && next.model.id === change.id);
      } else {
        accepted(await daemon.request('set_thinking', { thinking: change.thinking }, target));
        actual = await waitForConfig(daemon, signal, current, next => next.thinking === change.thinking);
      }
      signal.throwIfAborted();
      actual = current() ?? actual;
      observe();
      const { configOptions } = sessionConfig(actual, sessionMode(actual, this.autoApprove));
      return { configOptions };
    });
    this.#work = work.then(() => {}, () => {});
    return work;
  }
}

export function liveSnapshot(daemon: SessionClient, session: string): SessionSnapshot | undefined {
  const state = daemon.readAttachment(session)?.state;
  return state?.status === 'live' ? state.snapshot : undefined;
}

function waitForConfig(daemon: SessionClient, signal: AbortSignal, current: () => SessionSnapshot | undefined,
  matches: (snapshot: SessionSnapshot) => boolean): Promise<SessionSnapshot> {
  return new Promise((resolve, reject) => {
    const finish = () => {
      unsubscribe(); clearTimeout(timer); signal.removeEventListener('abort', abort);
    };
    const abort = () => { finish(); reject(signal.reason); };
    const check = () => {
      if (signal.aborted) { abort(); return; }
      const snapshot = current();
      if (snapshot && matches(snapshot)) { finish(); resolve(snapshot); }
    };
    const unsubscribe = daemon.subscribe(check);
    const timer = setTimeout(() => { finish(); reject(new Error('Timed out waiting for the daemon session config')); }, 5_000);
    signal.addEventListener('abort', abort, { once: true });
    check();
  });
}
