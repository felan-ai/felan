import { describe, expect, it } from 'vitest';
import { MAX_VOICE_FRAME_BYTES, VoiceFrameDecoder, encodeVoiceFrame } from '../src/index.js';

const encoder = new TextEncoder();

describe('voice frame encoding and decoding', () => {
  it('encodes newline-delimited JSON as Uint8Array and keeps split multibyte characters', () => {
    const value = { text: 'Hi é 👋\nHello' };
    const bytes = encodeVoiceFrame(value);
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(new TextDecoder().decode(bytes)).toBe(`${JSON.stringify(value)}\n`);
    const split = bytes.indexOf(0xc3) + 1;
    const decoder = new VoiceFrameDecoder();
    expect(decoder.push(bytes.subarray(0, split))).toEqual([]);
    expect(decoder.push(bytes.subarray(split, bytes.length - 1))).toEqual([]);
    expect(decoder.push(bytes.subarray(-1))).toEqual([value]);
  });

  it('reads several frames and reuses pending bytes across pushes', () => {
    const decoder = new VoiceFrameDecoder();
    expect(decoder.push(encoder.encode('1\n{"a":'))).toEqual([1]);
    expect(decoder.push(new Uint8Array())).toEqual([]);
    expect(decoder.push(encoder.encode('2}\ntrue\nnull\n"par'))).toEqual([{ a: 2 }, true, null]);
    expect(decoder.push(encoder.encode('tial"\n[]\n'))).toEqual(['partial', []]);
  });

  it('accepts exactly 256 KiB including the newline and counts bytes, not characters', () => {
    const empty = { session: 'é' };
    const value = { session: 'é' + 'x'.repeat(MAX_VOICE_FRAME_BYTES - encodeVoiceFrame(empty).length) };
    const bytes = encodeVoiceFrame(value);
    expect(bytes.length).toBe(MAX_VOICE_FRAME_BYTES);
    const split = bytes.indexOf(0xc3) + 1;
    const decoder = new VoiceFrameDecoder();
    expect(decoder.push(bytes.subarray(0, split))).toEqual([]);
    expect(decoder.push(bytes.subarray(split))).toEqual([value]);
    expect(() => encodeVoiceFrame({ session: value.session + 'x' })).toThrow('Voice control frame exceeds 256 KiB.');
  });

  it('limits each frame rather than the whole chunk', () => {
    const frame = encodeVoiceFrame('x'.repeat(MAX_VOICE_FRAME_BYTES / 2));
    const chunk = new Uint8Array(frame.length * 3);
    for (let index = 0; index < 3; index++) chunk.set(frame, index * frame.length);
    expect(new VoiceFrameDecoder().push(chunk)).toEqual(Array(3).fill('x'.repeat(MAX_VOICE_FRAME_BYTES / 2)));
  });

  it.each([false, true])('rejects an oversized frame with newline=%s before decoding', newline => {
    const bytes = new Uint8Array(MAX_VOICE_FRAME_BYTES + (newline ? 1 : 0)).fill(32);
    if (newline) bytes[bytes.length - 1] = 10;
    expect(() => new VoiceFrameDecoder().push(bytes)).toThrow('Voice control frame exceeds 256 KiB.');
    const decoder = new VoiceFrameDecoder();
    expect(decoder.push(bytes.subarray(0, 20))).toEqual([]);
    expect(() => decoder.push(bytes.subarray(20))).toThrow('Voice control frame exceeds 256 KiB.');
  });

  it.each([
    new Uint8Array([0xff, 10]), new Uint8Array([0xc3, 10]),
    new Uint8Array([0xef, 0xbb, 0xbf, 123, 125, 10]),
    encoder.encode('{\n'), encoder.encode('\n'),
  ])('rejects invalid UTF-8, a BOM or invalid JSON %#', bytes => {
    expect(() => new VoiceFrameDecoder().push(bytes)).toThrow();
  });

  it('rejects a BOM split across chunks and at the start of a later frame', () => {
    const decoder = new VoiceFrameDecoder();
    expect(decoder.push(new Uint8Array([0xef, 0xbb]))).toEqual([]);
    expect(() => decoder.push(new Uint8Array([0xbf, 123, 125, 10]))).toThrow();
    expect(() => new VoiceFrameDecoder().push(encoder.encode('1\n\ufeff{}\n'))).toThrow();
  });

  it('rejects values without a JSON representation', () => {
    expect(() => encodeVoiceFrame(undefined)).toThrow('Invalid voice control frame.');
    expect(() => encodeVoiceFrame(1n)).toThrow();
  });
});
