import { utf8Length } from '../utf8.js';
import type { VoiceTranscriptLine } from '../contracts.js';
import { excerpt } from './text.js';

const FULL_FRAMING = 'The user said this on a Felan Voice call. It was transcribed from speech, so expect recognition errors and go by the whole request. Your final answer is read aloud: open with one or two plain sentences that give the outcome, with any names or numbers in the sentences themselves, then any detail. If this arrives while you are working, reply promptly with a short status, then continue.';
const CONTINUED_FRAMING = 'Said on the same Felan Voice call; the earlier voice call notes still apply.';

export function voiceRequest(request: string, full: boolean, transcript: readonly VoiceTranscriptLine[] = []): string {
  const lines = transcript.slice(-6).flatMap(line => {
    const text = excerpt(line.text, 300).replace(/[<>]/gu, '').trim();
    return text ? [`${line.speaker}: ${text}`] : [];
  });
  while (utf8Length(lines.join('\n')) > 1500) lines.shift();
  return `${request}\n\n<voice_call>\n${full ? FULL_FRAMING : CONTINUED_FRAMING}${lines.length ? `\nRecent call, for context only:\n${lines.join('\n')}` : ''}\n</voice_call>`;
}

export function stripVoiceRequest(text: string): string {
  const start = text.lastIndexOf('\n\n<voice_call>\n');
  return start !== -1 && text.trimEnd().endsWith('</voice_call>') ? text.slice(0, start) : text;
}
