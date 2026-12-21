import type { Socket } from 'node:net';
import { MAX_VOICE_FRAME_BYTES, VoiceFrameDecoder } from '@felan-ai/voice-protocol';
export { VOICE_BUILD } from '../version.js';

export const HANDSHAKE_TIMEOUT_MS = 10_000;

export function sendVoiceFrame(socket: Socket, frame: Uint8Array): void {
  if (socket.destroyed) return;
  if (socket.writableLength + frame.length > 2 * MAX_VOICE_FRAME_BYTES) socket.destroy();
  else socket.write(frame);
}

export function receiveVoiceFrames(socket: Socket, onFrame: (value: unknown) => void): void {
  const decoder = new VoiceFrameDecoder();
  socket.on('data', (chunk: Buffer) => {
    try {
      for (const frame of decoder.push(chunk)) {
        if (socket.destroyed) break;
        onFrame(frame);
      }
    } catch (error) {
      socket.destroy(new Error('Invalid voice control frame.', { cause: error }));
    }
  });
}
