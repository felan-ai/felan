import { expect, it } from 'vitest';
import { parseOperationResult, parseSchema, SetupCatalogSchema, SetupStartSchema, SetupStatusSchema } from '../src/index.js';

it('exposes method availability and display metadata without credential values', () => {
  const catalog = { providers: [{ id: 'provider', label: 'Provider', configured: true,
    methods: ['oauth', 'api_key'], subscription: true, apiKeyLogin: false, apiKeyName: 'Ambient credentials',
    oauthLabel: 'Use subscription', status: { type: 'oauth', source: 'OAuth' } }],
  credentials: [{ id: 'provider', label: 'Provider', type: 'oauth', subscription: true }], dependencies: [] };
  expect(parseOperationResult('host.setup.catalog', catalog)).toEqual(catalog);
  expect(() => parseOperationResult('host.setup.catalog', { ...catalog, providers: [{ ...catalog.providers[0], apiKey: 'secret' }] })).toThrow();
  expect(() => parseOperationResult('host.setup.catalog', { ...catalog, credentials: [{ ...catalog.credentials[0], refreshToken: 'secret' }] })).toThrow();
});

it('keeps the legacy catalog strict and accepts automatic install metadata only in setup status', () => {
  const dependency = { id: 'fixture', label: 'Fixture', description: '', enabled: true,
    available: false, installable: true, needsSetup: true };
  const catalog = { providers: [], credentials: [], dependencies: [dependency] };
  const metadata = { purpose: 'Reads documents', timing: 'first-use', source: 'managed', installing: true, failure: 'Previous install failed' };
  const enriched = { ...catalog, dependencyInstalls: 'allow', dependencies: [{ ...dependency, ...metadata }] };
  expect(parseSchema(SetupCatalogSchema, catalog)).toEqual(catalog);
  for (const [field, value] of Object.entries(metadata)) {
    expect(() => parseSchema(SetupCatalogSchema, { ...catalog, dependencies: [{ ...dependency, [field]: value }] }), field).toThrow();
  }
  expect(() => parseSchema(SetupCatalogSchema, { ...catalog, dependencyInstalls: 'allow' })).toThrow();
  expect(parseSchema(SetupStatusSchema, catalog)).toEqual(catalog);
  expect(parseSchema(SetupStatusSchema, enriched)).toEqual(enriched);
  expect(() => parseOperationResult('host.setup.catalog', enriched)).toThrow();
  expect(parseOperationResult('host.setup.status', enriched)).toEqual(enriched);
});

it('accepts stored-credential removal without a protocol confirmation', () => {
  expect(parseSchema(SetupStartSchema, { kind: 'logout', provider: 'provider' })).toEqual({ kind: 'logout', provider: 'provider' });
  expect(parseOperationResult('host.setup.start', { id: 'job', kind: 'logout', state: 'running', message: 'Removing credentials' }).kind).toBe('logout');
});
