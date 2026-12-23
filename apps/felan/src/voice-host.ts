import { closeSync, writeSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { DAEMON_VERSION } from '@felan-ai/daemon/version';
import { INTERACTION_KINDS } from '@felan-ai/session-protocol';
import { runVoiceApp, VoiceAlreadyRunningError, type VoiceAppHost } from '@felan-ai/voice-app/bootstrap';
import { clientConfigurationRoot, clientDaemonTarget, getClientAgentDir } from './client-application.js';
import { FelanAccount } from './client/account/index.js';
import { newRequestId, SessionClient } from './client/client.js';
import { storedSource } from './client/stored-source.js';
import { uiText } from './client/ui.js';
import { resolveClientHostComposition } from './daemon-entrypoint.js';
import { FELAN_VERSION } from './version.js';
import { readLegacyVoiceSettings } from './providers/legacy-voice-settings.js';
import { voiceSessionClient } from './voice/session-client.js';

const log = (line: string) => process.stderr.write(`${uiText(line).replace(/\s+/gu, ' ').trim()}\n`);

export async function runVoiceHost(args: readonly string[] = process.argv.slice(2)): Promise<number> {
  const lifetime = new AbortController();
  const stop = () => lifetime.abort();
  try {
    const { values } = parseArgs({ args: [...args], options: {
      'agent-dir': { type: 'string' }, 'daemon-runtime': { type: 'string' },
    } });
    for (const [name, value] of Object.entries(values)) {
      if (!value || value.includes('\0')) throw new Error(`Invalid --${name} directory.`);
    }
    const options = { agentDir: values['agent-dir'] ?? getClientAgentDir(),
      ...(values['daemon-runtime'] ? { daemonRuntime: values['daemon-runtime'] } : {}) };
    const target = clientDaemonTarget(options);
    const host: VoiceAppHost = {
      newRequestId,
      readLegacySettings: () => readLegacyVoiceSettings(target.kind === 'production' ? target.agentDir : join(target.directory, 'agent')),
      async createSessionClient(interactionKinds) {
        const kinds = interactionKinds.map(value => {
          const kind = INTERACTION_KINDS.find(candidate => candidate === value);
          if (!kind) throw new Error(`Unsupported voice interaction kind: ${value}.`);
          return kind;
        });
        const expectedComposition = await resolveClientHostComposition(target);
        const client = new SessionClient({ target, clientVersion: FELAN_VERSION, expectedDaemonVersion: DAEMON_VERSION,
          expectedComposition, kind: 'headless', interactionKinds: kinds, reconnectDelayMs: 250, reconnectMaxDelayMs: 5_000 });
        const account = new FelanAccount({ agentDir: clientConfigurationRoot(options), client: { kind: 'voice', version: FELAN_VERSION } });
        // Voice plays no live text. It does its session work in one queue, and Felan keeps a command for minutes, so a request to
        // another device must end early. An open and one request together stay below voice's 30-second limit for a tool call.
        return voiceSessionClient(client, account, storedSource(account, { presence: false, timeouts: { openMs: 10_000, requestMs: 15_000 } }));
      },
    };
    process.on('SIGINT', stop);
    process.on('SIGTERM', stop);
    try {
      await runVoiceApp({ agentDir: clientConfigurationRoot(options), host, log, signal: lifetime.signal, onReady() {
        try { writeSync(3, new Uint8Array([1])); }
        catch { return; }
        closeSync(3);
      } });
      return 0;
    } finally {
      process.off('SIGINT', stop);
      process.off('SIGTERM', stop);
    }
  } catch (error) {
    log(error instanceof Error ? error.message : String(error));
    return error instanceof VoiceAlreadyRunningError ? 2 : 1;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exitCode = await runVoiceHost();
