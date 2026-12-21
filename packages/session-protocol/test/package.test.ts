import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import * as protocol from '../src/index.js';

describe('public package boundary', () => {
  it('ships a single ESM export and one direct dependency at intended 0.6.1', () => {
    const manifest = JSON.parse(readFileSync(resolve(import.meta.dirname, '../package.json'), 'utf8'));
    expect(manifest.version).toBe('0.6.1');
    expect(manifest.type).toBe('module');
    expect(manifest.dependencies).toEqual({ typebox: '1.3.27' });
    expect(Object.keys(manifest.exports)).toEqual(['.']);
    expect(protocol).toHaveProperty('ClientEnvelopeSchema');
    expect(protocol).toHaveProperty('StoredEventRowSchema');
  });

  it('exports voice broker schemas without voice app settings or initial item schemas', () => {
    for (const name of ['HostVoiceConnectParamsSchema', 'HostVoiceConnectResultSchema', 'HostVoiceModelsSchema', 'HostVoiceRouteParamsSchema', 'HostVoiceRouteResultSchema']) {
      expect(protocol).toHaveProperty(name);
    }
    for (const name of ['VoiceConfigSchema', 'VOICE_LANGUAGES', 'VoiceInitialItemSchema']) expect(protocol).not.toHaveProperty(name);
    expect(protocol.ConfigValuesSchema.properties).not.toHaveProperty('voice');
    expect(Object.keys(protocol.OperationSchemas['host.voice.connect'].properties)).toEqual(['provider', 'model', 'offer', 'session']);
  });
});
