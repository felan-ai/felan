import { fileURLToPath } from 'node:url';

export function resolveInstalledVoiceHostEntrypoint(): string {
  return fileURLToPath(import.meta.resolve('@felan-ai/felan/voice-host'));
}
