import { chmod, copyFile, mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgyEvent, AgyProcess, AgyProcessOptions } from '../src/contracts.js';
import { agyArguments, parseAgyLine, startAgy } from '../src/process.js';

const modelOptions = { model: 'gemini-4-hydrogen-low', agent: 'felan', settingsJson: '{"allow":[]}' };

function waitForEvent<K extends AgyEvent['kind']>(events: AgyEvent[], kind: K, index = 0) {
  return vi.waitFor(() => {
    const event = events.filter((item): item is Extract<AgyEvent, { kind: K }> => item.kind === kind)[index];
    if (!event) throw new Error(`Missing ${kind} event ${index + 1}; got ${events.map(item => item.kind).join(', ')}`);
    return event;
  }, { timeout: 10_000, interval: 25 });
}

function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ESRCH') return false;
    throw error;
  }
}

describe('agyArguments', () => {
  it('passes only the stream, model, agent and settings flags for a new conversation', () => {
    expect(agyArguments(modelOptions)).toEqual([
      '--input-format', 'stream-json',
      '--output-format', 'stream-json',
      '--disable-slash-commands',
      '--model', modelOptions.model,
      '--agent', modelOptions.agent,
      '--settings', modelOptions.settingsJson,
    ]);
  });

  it('adds only the conversation flag and id for a resumed conversation', () => {
    expect(agyArguments({ ...modelOptions, conversationId: 'continued' })).toEqual([
      ...agyArguments(modelOptions), '--conversation', 'continued',
    ]);
  });
});

describe('parseAgyLine', () => {
  it('omits absent init fields', () => {
    expect(parseAgyLine('{"event":"init","init":{"agent":"felan"}}')).toEqual({ kind: 'init', agent: 'felan' });
  });

  it.each([
    'not JSON',
    '123',
    'null',
    '[]',
    '{"event":"unrecognized"}',
    '{"event":"step_update","step_update":[]}',
    '{"event":"step_update","step_update":{"text_delta":3}}',
    '{"event":"result","result":null}',
  ])('skips invalid or unsupported records: %s', (line) => {
    expect(parseAgyLine(line)).toBeUndefined();
  });
});

// The fake agy is a shebang script and stop() signals a process group. Windows has neither, and the provider never starts agy there.
describe.skipIf(process.platform === 'win32')('startAgy', () => {
  let dir: string;
  let executable: string;
  const children: AgyProcess[] = [];

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'felan-fake-agy-'));
    executable = join(dir, 'fake agy');
    await copyFile(new URL('./fixtures/fake-agy.mjs', import.meta.url), executable);
    await chmod(executable, 0o755);
  });

  afterEach(async () => {
    await Promise.all(children.splice(0).map(child => child.stop()));
    await rm(dir, { recursive: true, force: true });
  });

  function launch(overrides: Partial<AgyProcessOptions> = {}) {
    const events: AgyEvent[] = [];
    const child = startAgy({
      ...modelOptions,
      executable,
      cwd: dir,
      ...overrides,
      onEvent: (event) => {
        events.push(event);
        overrides.onEvent?.(event);
      },
    });
    children.push(child);
    return { child, events };
  }

  it('receives init before sending anything, then completes two turns in the same conversation', async () => {
    const { child, events } = launch({ conversationId: 'continued' });
    expect(await waitForEvent(events, 'init')).toEqual({
      kind: 'init', conversationId: 'continued', agent: modelOptions.agent, model: modelOptions.model,
    });
    expect(events.map(event => event.kind)).toEqual(['init']);

    const prompt = 'First line\n"Second line" with Unicode \u{1f642}';
    child.send(prompt);
    expect(await waitForEvent(events, 'result')).toMatchObject({
      result: { conversation_id: 'continued', status: 'SUCCESS', response: prompt, usage: { input_tokens: 10 } },
    });
    child.send('Next turn');
    expect(await waitForEvent(events, 'result', 1)).toMatchObject({
      result: { conversation_id: 'continued', status: 'SUCCESS', response: 'Next turn', usage: { input_tokens: 20 } },
    });
    expect(events.map(event => event.kind)).toEqual(['init', 'step', 'step', 'result', 'step', 'step', 'result']);
    expect(events[1]).toMatchObject({ step: { state: 'ACTIVE', text_delta: prompt } });
    expect(events[2]).toMatchObject({ step: { state: 'DONE', usage: { output_tokens: 6, thinking_tokens: 2 } } });
  });

  it('preserves active, completed and denied tool steps', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:tool');
    expect(await waitForEvent(events, 'result')).toMatchObject({ result: { response: 'alpha.txt' } });
    expect(events[1]).toMatchObject({
      kind: 'step', step: { step_index: 1, state: 'ACTIVE', step_type: 'tool', tool_name: 'mcp_felan_ls' },
    });
    expect(events[2]).toMatchObject({
      kind: 'step', step: { step_index: 1, state: 'DONE', tool_info: { name: 'mcp_felan_ls', output: 'alpha.txt' } },
    });

    child.send('fake-agy:denied-tool');
    await waitForEvent(events, 'result', 1);
    expect(events[7]).toMatchObject({
      kind: 'step',
      step: {
        state: 'ERROR', tool_name: 'read_file', tool_info: {
          name: 'read_file', parameters: { Path: '/x' }, error: { type: 'TOOL_ERROR', message: expect.stringContaining('denied') },
        },
      },
    });
  });

  it('accepts a top-level result without copying the event key into the result', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:top-level');
    const { result } = await waitForEvent(events, 'result');
    expect(result).toMatchObject({ status: 'SUCCESS', response: 'Top-level result' });
    expect(result).not.toHaveProperty('event');
  });

  it('reassembles split UTF-8 lines and ignores malformed or unknown lines', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:split');
    expect(await waitForEvent(events, 'result')).toMatchObject({ result: { response: '\u{1f642} split across chunks' } });
    expect(events.map(event => event.kind)).toEqual(['init', 'result']);
  });

  it('stops the child when a line exceeds 16 MiB without a newline', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:oversized');
    expect(await waitForEvent(events, 'exit')).toEqual({ kind: 'exit', code: null, signal: 'SIGTERM', stderr: '' });
    expect(events.map(event => event.kind)).toEqual(['init', 'exit']);
  });

  it('keeps only the final 8 KiB of stderr', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:stderr');
    expect(await waitForEvent(events, 'exit')).toEqual({
      kind: 'exit', code: 0, signal: null, stderr: `${'x'.repeat(8 * 1024 - 4)}tail`,
    });
  });

  it('delivers the last stdout record before a single normal exit and ignores send after exit', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:exit-zero');
    await waitForEvent(events, 'exit');
    await child.exited;
    await child.stop();
    expect(() => child.send('ignored')).not.toThrow();
    expect(events.map(event => event.kind)).toEqual(['init', 'result', 'exit']);
    expect(events[1]).toMatchObject({ result: { response: 'Last record' } });
    expect(events[2]).toEqual({ kind: 'exit', code: 0, signal: null, stderr: '' });
  });

  it('reports the code and stderr for a non-zero exit', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:exit-nonzero');
    expect(await waitForEvent(events, 'exit')).toEqual({ kind: 'exit', code: 7, signal: null, stderr: 'fake failure\n' });
  });

  it.each([
    ['missing executable', 'missing-agy', 'ENOENT'],
    ['invalid executable', '', 'file'],
  ])('emits a single exit for a %s', async (_label, path, diagnostic) => {
    const { child, events } = launch({ executable: path && join(dir, path) });
    expect(await waitForEvent(events, 'exit')).toMatchObject({
      code: null, signal: null, stderr: expect.stringContaining(diagnostic),
    });
    await child.exited;
    expect(events).toHaveLength(1);
  });

  it('handles a broken stdin pipe without throwing or producing an unhandled error', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:close-stdin');
    await waitForEvent(events, 'result');
    expect(() => child.send('ignored')).not.toThrow();
    await child.stop();
  });

  it('keeps reading and still resolves exited when every listener call throws', async () => {
    const { child, events } = launch({ onEvent: () => { throw new Error('test listener'); } });
    await waitForEvent(events, 'init');
    child.send('continues reading');
    await waitForEvent(events, 'result');
    await child.stop();
    await child.exited;
    expect(events.map(event => event.kind)).toEqual(['init', 'step', 'step', 'result', 'exit']);
  });

  it('escalates to SIGKILL when SIGTERM is ignored and shares the same stop promise', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:ignore-term');
    expect(await waitForEvent(events, 'result')).toMatchObject({ result: { response: 'Ignoring SIGTERM' } });
    const stopped = child.stop();
    expect(child.stop()).toBe(stopped);
    expect(await waitForEvent(events, 'exit')).toEqual({ kind: 'exit', code: null, signal: 'SIGKILL', stderr: '' });
    await stopped;
    expect(child.stop()).toBe(stopped);
  });

  it('stops a grandchild in the same process group', async () => {
    const { child, events } = launch();
    await waitForEvent(events, 'init');
    child.send('fake-agy:grandchild');
    expect(await waitForEvent(events, 'result')).toMatchObject({ result: { response: 'Grandchild ready' } });
    const pid = Number(await readFile(join(dir, 'grandchild.pid'), 'utf8'));
    expect(Number.isInteger(pid) && pid > 0).toBe(true);
    expect(isAlive(pid)).toBe(true);
    await child.stop();
    await vi.waitFor(() => expect(isAlive(pid)).toBe(false), { timeout: 10_000, interval: 50 });
  });
});
