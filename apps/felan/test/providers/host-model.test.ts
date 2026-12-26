import { parseOperationResult } from '@felan-ai/session-protocol';
import { expect, it, vi } from 'vitest';
import { createHostModel } from '../../src/providers/host-model.js';

type Runtime = Parameters<typeof createHostModel>[0]['models'];
type Model = Awaited<ReturnType<Runtime['getAvailable']>>[number];
type Answer = Awaited<ReturnType<Runtime['completeSimple']>>;

const model = (provider: string, id: string, input: Model['input'] = ['text']) => ({ provider, id, input }) as Model;
const haiku = model('anthropic', 'claude-haiku-4-5');
const opus = model('anthropic', 'claude-opus-4-5');
const mini = model('openai', 'gpt-5-mini');
const reply = (text: string, stopReason: Answer['stopReason'] = 'stop') => ({ role: 'assistant', stopReason, content: [{ type: 'thinking', thinking: 'private' }, { type: 'text', text }] }) as Answer;

function fixture(available: Model[], options: { defaultModel?: { provider: string; id: string }; timeoutMs?: number } = {}) {
  const models = {
    getAvailable: vi.fn<Runtime['getAvailable']>().mockResolvedValue(available),
    completeSimple: vi.fn<Runtime['completeSimple']>().mockResolvedValue(reply('  fix: cap the retry delay\n')),
  };
  return { models, host: createHostModel({ models, defaultModel: async () => options.defaultModel, ...(options.timeoutMs ? { timeoutMs: options.timeoutMs } : {}) }) };
}

it('answers with a low-tier model and sends the instructions as the system prompt', async () => {
  const { host, models } = fixture([opus, haiku]);
  const result = await host.invoke({ input: 'diff --git a/a.ts b/a.ts', instructions: 'Write a commit message.' });
  expect(parseOperationResult('host.model.invoke', result)).toEqual({ text: 'fix: cap the retry delay', model: { provider: 'anthropic', id: 'claude-haiku-4-5' } });
  expect(models.getAvailable).toHaveBeenCalledExactlyOnceWith(undefined, { signal: expect.any(AbortSignal) });
  const [used, context, call] = models.completeSimple.mock.calls[0]!;
  expect(used).toBe(haiku);
  expect(context).toEqual({ systemPrompt: 'Write a commit message.', messages: [{ role: 'user', content: 'diff --git a/a.ts b/a.ts', timestamp: expect.any(Number) }] });
  expect(call).toMatchObject({ reasoning: 'minimal', maxRetries: 0 });
});

it('keeps the automatic pick with the provider of the default model', async () => {
  const anthropic = fixture([mini, haiku, opus], { defaultModel: opus });
  expect((await anthropic.host.invoke({ input: 'Hello' })).model).toEqual({ provider: 'anthropic', id: 'claude-haiku-4-5' });
  const openai = fixture([haiku, mini], { defaultModel: model('openai', 'gpt-5') });
  expect((await openai.host.invoke({ input: 'Hello' })).model).toEqual({ provider: 'openai', id: 'gpt-5-mini' });
});

it('uses the cheapest tier that has a model and skips models without text input', async () => {
  const { host, models } = fixture([model('anthropic', 'claude-haiku-4-5', ['image']), opus]);
  expect((await host.invoke({ input: 'Hello' })).model).toEqual({ provider: 'anthropic', id: 'claude-opus-4-5' });
  expect(models.completeSimple.mock.calls[0]![1]).not.toHaveProperty('systemPrompt');
});

it('uses the requested model and refuses one that is not available', async () => {
  const { host, models } = fixture([haiku, opus]);
  expect((await host.invoke({ input: 'Hello', model: { provider: 'anthropic', id: 'claude-opus-4-5' } })).model).toEqual({ provider: 'anthropic', id: 'claude-opus-4-5' });
  await expect(host.invoke({ input: 'Hello', model: { provider: 'openai', id: 'gpt-5-mini' } })).rejects.toThrow('The chosen model is not available.');
  expect(models.completeSimple).toHaveBeenCalledTimes(1);
});

it('says when no provider is connected', async () => {
  await expect(fixture([]).host.invoke({ input: 'Hello' })).rejects.toThrow('No model is available. Connect a model provider first.');
});

it('reports failures without upstream details', async () => {
  const { host, models } = fixture([haiku]);
  models.completeSimple.mockRejectedValueOnce(new Error('401 Bearer synthetic-credential'));
  await expect(host.invoke({ input: 'Hello' })).rejects.toThrow(/^The model could not answer\.$/u);
  models.completeSimple.mockResolvedValueOnce(reply('partial', 'error'));
  await expect(host.invoke({ input: 'Hello' })).rejects.toThrow(/^The model could not answer\.$/u);
  models.completeSimple.mockResolvedValueOnce(reply('   '));
  await expect(host.invoke({ input: 'Hello' })).rejects.toThrow(/^The model could not answer\.$/u);
  models.getAvailable.mockRejectedValueOnce(new Error('synthetic-private-header'));
  await expect(host.invoke({ input: 'Hello' })).rejects.toThrow(/^Could not check the available models\.$/u);
});

it('stops when the caller disconnects or the deadline passes', async () => {
  const waiting = fixture([haiku], { timeoutMs: 20 });
  waiting.models.completeSimple.mockImplementation((_model, _context, call) => new Promise((_resolve, reject) => {
    call?.signal?.addEventListener('abort', () => reject(new Error('aborted')));
  }));
  await expect(waiting.host.invoke({ input: 'Hello' })).rejects.toThrow('The model could not answer.');
  const controller = new AbortController();
  controller.abort();
  const cancelled = fixture([haiku]);
  await expect(cancelled.host.invoke({ input: 'Hello' }, controller.signal)).rejects.toThrow('The model could not answer.');
  expect(cancelled.models.getAvailable).not.toHaveBeenCalled();
});
