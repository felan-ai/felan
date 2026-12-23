import { readdirSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { PUBLISHED_CHANGE_TYPES, SNAPSHOT_RULES, SNAPSHOT_RULES_VERSION, parsePublishedEvent, snapshotPart, type PublishedEvent } from '../src/index.js';

type Recording = {
  name: string;
  description: string;
  rows: unknown[];
  snapshot: { seq: number; rulesVersion: number; rows: number[] };
};

const directory = new URL('../recorded/', import.meta.url);
const recordings = readdirSync(directory).filter(file => file.endsWith('.json')).sort().map(file => ({
  file,
  recording: JSON.parse(readFileSync(new URL(file, directory), 'utf8')) as Recording,
}));

function fold(rows: PublishedEvent[]): number[] {
  const kept = new Map<string, Map<string | undefined, number>>();
  for (const row of rows) {
    const change = snapshotPart(row.change);
    if (!change) continue;
    const { part, key, ended, endsParts } = change;
    for (const endedPart of endsParts ?? []) kept.delete(endedPart);
    if (ended) kept.get(part)?.delete(key);
    else {
      const entries = kept.get(part) ?? new Map();
      entries.set(key, row.seq);
      kept.set(part, entries);
    }
  }
  return [...kept.values()].flatMap(entries => [...entries.values()]).sort((a, b) => a - b);
}

function expectFrozen(value: unknown): void {
  if (value === null || typeof value !== 'object') return;
  expect(Object.isFrozen(value)).toBe(true);
  for (const child of Object.values(value)) expectFrozen(child);
}

describe('snapshot rules', () => {
  it('exports versioned, deeply frozen JSON data for exactly the published change types', () => {
    expect(SNAPSHOT_RULES_VERSION).toBe(1);
    expect(Object.keys(SNAPSHOT_RULES).sort()).toEqual([...PUBLISHED_CHANGE_TYPES].sort());
    expect(JSON.parse(JSON.stringify(SNAPSHOT_RULES))).toStrictEqual(SNAPSHOT_RULES);
    expectFrozen(SNAPSHOT_RULES);
  });

  it.each(['running', 'waiting', 'cancelling'] as const)('keeps the run and its tools when the run is %s', state => {
    expect(snapshotPart({ type: 'run.updated', run: { state } })).toStrictEqual({ part: 'run', ended: false });
  });

  it.each(['idle', 'interrupted'] as const)('keeps the run but ends tools when the run is %s', state => {
    expect(snapshotPart({ type: 'run.updated', run: { state } })).toStrictEqual({ part: 'run', ended: false, endsParts: ['tool'] });
  });

  it.each(['running', 'completed', 'failed', 'interrupted'] as const)('classifies a %s tool by its ID', state => {
    const tool = { id: 'tool-1', name: 'count', message: 'answer', state, output: '', truncated: false };
    expect(snapshotPart({ type: 'tool.updated', tool })).toStrictEqual({ part: 'tool', key: 'tool-1', ended: state !== 'running' });
  });
});

describe('recorded streams', () => {
  it.each(recordings)('rebuilds the snapshot for $file', ({ file, recording }) => {
    expect(recording.name).toBe(file.slice(0, -'.json'.length));
    expect(recording.description).not.toBe('');
    const rows = recording.rows.map(parsePublishedEvent);
    expect(rows.map(row => row.seq)).toEqual(rows.map((_, index) => index + 1));
    expect(recording.snapshot).toStrictEqual({ seq: rows.at(-1)?.seq, rulesVersion: SNAPSHOT_RULES_VERSION, rows: fold(rows) });
  });
});
