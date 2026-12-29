import { startVoiceHelper, VoiceHelperUnavailableError, type VoiceHelper } from '@felan-ai/voice';
import type { AudioPeer } from '../contracts.js';

export async function createAudioPeer(start: () => Promise<VoiceHelper> = startVoiceHelper): Promise<AudioPeer> {
  let helper: VoiceHelper;
  try {
    helper = await start();
  } catch (error) {
    if (error instanceof VoiceHelperUnavailableError) {
      throw new Error(`The voice helper is not available for ${process.platform}-${process.arch}.`, { cause: error });
    }
    throw error;
  }
  return {
    createOffer: options => helper.createOffer(options),
    applyAnswer: sdp => helper.applyAnswer(sdp),
    setInputMuted: muted => helper.setInputMuted(muted),
    setSpeakerSuppressed: suppressed => helper.setSpeakerSuppressed(suppressed),
    send: event => helper.send(event),
    onEvent: listener => helper.onEvent(listener),
    onState: listener => helper.onState(listener),
    onPlayback: listener => helper.onPlayback(listener),
    onLevel: listener => helper.onLevel(listener),
    close: () => helper.close(),
  };
}
