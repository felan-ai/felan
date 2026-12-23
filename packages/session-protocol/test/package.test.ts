import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import * as protocol from '../src/index.js';

describe('public package boundary', () => {
  it('ships one ESM entry, recorded JSON and one direct dependency at intended 0.7.0', () => {
    const manifest = JSON.parse(readFileSync(resolve(import.meta.dirname, '../package.json'), 'utf8'));
    expect(manifest.version).toBe('0.7.0');
    expect(manifest.type).toBe('module');
    expect(manifest.dependencies).toEqual({ typebox: '1.3.27' });
    expect(Object.keys(manifest.exports)).toEqual(['.', './recorded/*.json']);
    expect(manifest.files).toContain('recorded');
    const recorded = import.meta.resolve('@felan-ai/session-protocol/recorded/prompt-answer.json');
    expect(fileURLToPath(recorded)).toBe(resolve(import.meta.dirname, '../recorded/prompt-answer.json'));
    expect(JSON.parse(readFileSync(fileURLToPath(recorded), 'utf8')).name).toBe('prompt-answer');
    expect(protocol).toHaveProperty('ClientEnvelopeSchema');
    expect(protocol).toHaveProperty('StoredEventRowSchema');
    expect(protocol).toHaveProperty('SNAPSHOT_RULES');
    expect(protocol).toHaveProperty('SNAPSHOT_RULES_VERSION');
    expect(protocol).toHaveProperty('snapshotPart');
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
