import { readDaemonSettingsStore } from './settings-store.js';

export async function readLegacyVoiceSettings(agentDir: string): Promise<unknown> {
  return (await readDaemonSettingsStore(agentDir, () => {})).voice;
}
