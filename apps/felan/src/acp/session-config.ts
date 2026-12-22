import { RequestError, type SessionConfigOption, type SessionConfigSelectGroup, type SessionModeState } from '@agentclientprotocol/sdk/unstable';
import type { SessionSnapshot } from '@felan-ai/session-protocol';

export type AcpMode = 'ask' | 'auto';

const MODES = [
  { id: 'ask', name: 'Ask', description: 'Ask before commands, edits and other actions.' },
  { id: 'auto', name: 'Auto', description: 'Run tools without asking.' },
] as const;

export function sessionMode(snapshot: SessionSnapshot, autoApprove: boolean): AcpMode {
  return autoApprove || snapshot.policy.effective === 'host-default' ? 'auto' : 'ask';
}

export function sessionConfig(snapshot: SessionSnapshot, mode: AcpMode): { modes: SessionModeState; configOptions: SessionConfigOption[] } {
  const groups = new Map<string, SessionConfigSelectGroup>();
  for (const model of models(snapshot)) {
    let group = groups.get(model.provider);
    if (!group) {
      group = { group: model.provider, name: model.provider, options: [] };
      groups.set(model.provider, group);
    }
    group.options.push({ value: modelValue(model), name: model.label });
  }
  const configOptions: SessionConfigOption[] = [
    { id: 'mode', name: 'Mode', type: 'select', category: 'mode', currentValue: mode,
      options: MODES.map(({ id, ...item }) => ({ value: id, ...item })) },
    { id: 'model', name: 'Model', type: 'select', category: 'model', currentValue: modelValue(snapshot.model), options: [...groups.values()] },
  ];
  const levels = thinkingLevels(snapshot);
  if (levels.length) configOptions.push({ id: 'thinking', name: 'Thinking', type: 'select', category: 'thought_level',
    currentValue: snapshot.thinking, options: levels.map(value => ({ value, name: value })) });
  return { modes: { currentModeId: mode, availableModes: MODES.map(item => ({ ...item })) }, configOptions };
}

export function childConfigOptions(snapshot: SessionSnapshot): SessionConfigOption[] {
  const model = modelValue(snapshot.model);
  return [
    { id: 'model', name: 'Model', type: 'select', category: 'model', currentValue: model,
      options: [{ value: model, name: currentModel(snapshot)?.label ?? snapshot.model.id }] },
    { id: 'thinking', name: 'Thinking', type: 'select', category: 'thought_level', currentValue: snapshot.thinking,
      options: [{ value: snapshot.thinking, name: snapshot.thinking }] },
  ];
}

export function parseConfigChange(snapshot: SessionSnapshot, configId: string, value: string | boolean):
  | { kind: 'mode'; mode: AcpMode }
  | { kind: 'model'; provider: string; id: string }
  | { kind: 'thinking'; thinking: SessionSnapshot['thinking'] } {
  if (typeof value === 'string') {
    switch (configId) {
      case 'mode': {
        const mode = MODES.find(item => item.id === value);
        if (mode) return { kind: 'mode', mode: mode.id };
        break;
      }
      case 'model': {
        const model = models(snapshot).find(item => modelValue(item) === value);
        if (model) return { kind: 'model', provider: model.provider, id: model.id };
        break;
      }
      case 'thinking': {
        const thinking = thinkingLevels(snapshot).find(level => level === value);
        if (thinking) return { kind: 'thinking', thinking };
        break;
      }
    }
  }
  throw RequestError.invalidParams({ configId, value }, 'Unknown session config option or unsupported value');
}

function modelValue(model: SessionSnapshot['model']): string { return `${model.provider}/${model.id}`; }

function currentModel(snapshot: SessionSnapshot) {
  return snapshot.catalog.models.find(model => model.provider === snapshot.model.provider && model.id === snapshot.model.id);
}

function models(snapshot: SessionSnapshot) {
  return currentModel(snapshot) ? snapshot.catalog.models : [...snapshot.catalog.models, { ...snapshot.model, label: snapshot.model.id }];
}

function thinkingLevels(snapshot: SessionSnapshot): SessionSnapshot['thinking'][] {
  const levels = currentModel(snapshot)?.thinking;
  return levels && levels.length >= 2 ? [...new Set([...levels, snapshot.thinking])] : [];
}
