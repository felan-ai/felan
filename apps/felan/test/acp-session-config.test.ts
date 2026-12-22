import { RequestError } from '@agentclientprotocol/sdk/unstable';
import { describe, expect, it } from 'vitest';
import { parseConfigChange, sessionConfig, sessionMode, type AcpMode } from '../src/acp/session-config.js';
import { snapshot } from './client-fixtures.js';

function configuredSnapshot() {
  const state = snapshot();
  state.model = { provider: 'one', id: 'vendor/family/model' };
  state.thinking = 'high';
  state.catalog.models = [
    { ...state.model, label: 'Reasoner', thinking: ['off', 'low'] },
    { provider: 'two', id: 'model', label: 'Other model', thinking: ['off'] },
    { provider: 'one', id: 'fast', label: 'Fast model', thinking: ['off'] },
  ];
  return state;
}

describe('ACP session config', () => {
  it('orders options, groups models by provider and includes the active thinking level', () => {
    const config = sessionConfig(configuredSnapshot(), 'ask');
    expect(config.configOptions.map(option => option.id)).toEqual(['mode', 'model', 'thinking']);
    expect(config.configOptions[1]).toEqual({ id: 'model', name: 'Model', category: 'model', type: 'select', currentValue: 'one/vendor/family/model',
      options: [
        { group: 'one', name: 'one', options: [{ value: 'one/vendor/family/model', name: 'Reasoner' }, { value: 'one/fast', name: 'Fast model' }] },
        { group: 'two', name: 'two', options: [{ value: 'two/model', name: 'Other model' }] },
      ] });
    expect(config.configOptions[2]).toEqual({ id: 'thinking', name: 'Thinking', category: 'thought_level', type: 'select', currentValue: 'high',
      options: ['off', 'low', 'high'].map(level => ({ name: level, value: level })) });
  });

  it.each(['ask', 'auto'] satisfies AcpMode[])('reports %s in both mode fields', mode => {
    const { modes, configOptions } = sessionConfig(configuredSnapshot(), mode);
    expect(modes.currentModeId).toBe(mode);
    expect(modes.availableModes).toMatchObject([{ id: 'ask', name: 'Ask' }, { id: 'auto', name: 'Auto' }]);
    expect(configOptions[0]).toEqual({ id: 'mode', name: 'Mode', type: 'select', category: 'mode', currentValue: modes.currentModeId,
      options: modes.availableModes.map(({ id, ...item }) => ({ value: id, ...item })) });
  });

  it('derives Ask only for strict policy without auto-approval', () => {
    const state = snapshot();
    expect(sessionMode(state, false)).toBe('auto');
    expect(sessionMode(state, true)).toBe('auto');
    state.policy.effective = 'acp-strict';
    expect(sessionMode(state, false)).toBe('ask');
    expect(sessionMode(state, true)).toBe('auto');
  });

  it('offers the current model even when its provider is missing from the catalog', () => {
    const state = configuredSnapshot();
    state.model = { provider: 'missing', id: 'org/model' };
    expect(sessionConfig(state, 'ask').configOptions[1]).toMatchObject({ currentValue: 'missing/org/model', options: expect.arrayContaining([
      { group: 'missing', name: 'missing', options: [{ value: 'missing/org/model', name: 'org/model' }] },
    ]) });
    expect(parseConfigChange(state, 'model', 'missing/org/model')).toEqual({ kind: 'model', provider: 'missing', id: 'org/model' });
    expect(sessionConfig(state, 'ask').configOptions.map(option => option.id)).toEqual(['mode', 'model']);
  });

  it('omits thinking if the model offers only one level', () => {
    const state = configuredSnapshot();
    state.model = { provider: 'one', id: 'fast' };
    expect(sessionConfig(state, 'ask').configOptions.map(option => option.id)).toEqual(['mode', 'model']);
    expect(() => parseConfigChange(state, 'thinking', 'off')).toThrow(expect.objectContaining({ code: RequestError.invalidParams().code }));
  });

  it('parses offered settings without splitting model IDs', () => {
    const state = configuredSnapshot();
    expect(parseConfigChange(state, 'mode', 'ask')).toEqual({ kind: 'mode', mode: 'ask' });
    expect(parseConfigChange(state, 'mode', 'auto')).toEqual({ kind: 'mode', mode: 'auto' });
    expect(parseConfigChange(state, 'model', 'one/vendor/family/model')).toEqual({ kind: 'model', provider: 'one', id: 'vendor/family/model' });
    expect(parseConfigChange(state, 'thinking', 'low')).toEqual({ kind: 'thinking', thinking: 'low' });
    expect(parseConfigChange(state, 'thinking', 'high')).toEqual({ kind: 'thinking', thinking: 'high' });
  });

  it.each([
    ['unknown', 'ask'], ['mode', true], ['model', false], ['thinking', true],
    ['mode', 'automatic'], ['model', 'two/vendor/family/model'], ['model', 'vendor/family/model'], ['thinking', 'xhigh'],
  ] as const)('rejects %s = %s with invalid params', (id, value) => {
    expect(() => parseConfigChange(configuredSnapshot(), id, value)).toThrow(expect.objectContaining({ code: RequestError.invalidParams().code }));
  });
});
