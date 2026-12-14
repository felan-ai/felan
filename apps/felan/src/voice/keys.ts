import { startVoiceKeyMonitor, VoiceHelperUnavailableError, type VoiceKeyMonitor } from '@felan-ai/voice';

export type { VoiceKeyMonitor, VoiceKeyMonitorStatus } from '@felan-ai/voice';

export async function createVoiceKeys(start: () => Promise<VoiceKeyMonitor> = startVoiceKeyMonitor): Promise<VoiceKeyMonitor> {
  try {
    return await start();
  } catch (error) {
    if (error instanceof VoiceHelperUnavailableError) {
      throw new Error(`The voice helper is not available for ${process.platform}-${process.arch}.`, { cause: error });
    }
    throw error;
  }
}
