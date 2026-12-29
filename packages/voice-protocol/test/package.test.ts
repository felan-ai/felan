import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { describe, expect, expectTypeOf, it } from 'vitest';
import { Value } from 'typebox/value';
import * as protocol from '../src/index.js';
import { UPDATE } from './fixtures.js';

const root = resolve(import.meta.dirname, '..');

describe('public package boundary', () => {
  it('ships ESM, JSON Schema and one exact dependency at 0.1.1', () => {
    const manifest = JSON.parse(readFileSync(resolve(root, 'package.json'), 'utf8'));
    expect(manifest.name).toBe('@felan-ai/voice-protocol');
    expect(manifest.version).toBe('0.1.1');
    expect(manifest.type).toBe('module');
    expect(manifest.dependencies).toEqual({ typebox: '1.3.27' });
    expect(manifest.exports).toEqual({
      '.': { types: './dist/index.d.ts', import: './dist/index.js' },
      './schema.json': {
        types: './dist/voice-protocol.schema.d.ts', import: './dist/voice-protocol.schema.json', default: './dist/voice-protocol.schema.json',
      },
    });
    expect(manifest.files).toEqual(['dist', 'LICENSE', 'NOTICE', 'README.md']);
    expect(manifest.publishConfig).toEqual({ access: 'public', provenance: true });
    for (const entry of Object.values(manifest.exports) as { types: string; import: string }[]) {
      for (const path of [entry.types, entry.import]) expect(existsSync(resolve(root, path))).toBe(true);
    }
    for (const path of ['LICENSE', 'NOTICE', 'README.md']) expect(existsSync(resolve(root, path))).toBe(true);
  });

  it('ships the exported schemas through the schema.json export', () => {
    const path = createRequire(import.meta.url).resolve('@felan-ai/voice-protocol/schema.json');
    expect(JSON.parse(readFileSync(path, 'utf8'))).toEqual(protocol.VOICE_PROTOCOL_SCHEMAS);
    expect(Object.keys(protocol.VOICE_PROTOCOL_SCHEMAS)).toEqual([
      'greeting', 'legacyClientHello', 'clientHello', 'engineHello', 'mismatch', 'commandFrame', 'statusFrame', 'levelFrame',
    ]);
  });

  it('imports schema.json with a typed default export', async () => {
    const schema = await import('@felan-ai/voice-protocol/schema.json', { with: { type: 'json' } });
    expect(schema.default).toEqual(protocol.VOICE_PROTOCOL_SCHEMAS);
    expectTypeOf<typeof schema.default>().toEqualTypeOf<typeof protocol.VOICE_PROTOCOL_SCHEMAS>();
  });

  it('exports usable all-feature JSON Schemas and built runtime functions', async () => {
    const built = await import('@felan-ai/voice-protocol');
    expect(built.VOICE_PROTOCOL).toBe(protocol.VOICE_PROTOCOL);
    expect(built.VOICE_PROTOCOL_SCHEMAS).toEqual(protocol.VOICE_PROTOCOL_SCHEMAS);
    const samples = {
      greeting: protocol.engineGreeting('x'), legacyClientHello: protocol.legacyClientHello('felan-mac/1.2.3'),
      clientHello: protocol.clientHello(protocol.VOICE_FEATURES),
      engineHello: protocol.engineHello({ version: '0.1.0', build: 'x', features: protocol.VOICE_FEATURES }),
      mismatch: protocol.mismatchFrame(protocol.VOICE_PROTOCOLS),
      commandFrame: protocol.commandFrame({ type: 'settings', settings: { key: 'f8', language: 'bg', updates: 'immediate' } }, protocol.VOICE_FEATURES),
      statusFrame: protocol.statusFrame(UPDATE, protocol.VOICE_FEATURES),
      levelFrame: protocol.levelFrame({ input: 0.5, output: 0 }),
    };
    for (const key of Object.keys(samples) as (keyof typeof samples)[]) expect(Value.Check(protocol.VOICE_PROTOCOL_SCHEMAS[key], samples[key])).toBe(true);
  });

  it('keeps runtime sources free of Node imports and globals', () => {
    for (const file of readdirSync(resolve(root, 'src'))) {
      expect(readFileSync(resolve(root, 'src', file), 'utf8')).not.toMatch(/node:|\bBuffer\b|\bprocess\b/);
    }
  });
});
