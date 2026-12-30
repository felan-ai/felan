import { describe, expect, it } from 'vitest';
import type { SessionEntry } from '@felan-ai/agent-core';
import { boundMessage } from '../src/daemon/message-bounds.js';
import { projectPiMessage, promptInput } from '../src/daemon/projection.js';
import { splitPromptContext, splitQueuedPrompt, withPromptContext } from '../src/daemon/prompt-context.js';

const context = { from: 'voice', text: 'Said on a call.\nuser: Is the build ok?' };
const saved = 'Check the build.\n\n<client_context from="voice">\nSaid on a call.\nuser: Is the build ok?\n</client_context>';

function userEntry(content: string | { type: 'text'; text: string }[]): Extract<SessionEntry, { type: 'message' }> {
  return { id: 'entry', type: 'message', parentId: null, timestamp: new Date(0).toISOString(), message: { role: 'user', content, timestamp: 0 } };
}

describe('saved prompt context', () => {
  it('saves the context after the prompt and reads both back', () => {
    expect(withPromptContext('Check the build.', context)).toBe(saved);
    expect(splitPromptContext(saved)).toEqual({ text: 'Check the build.', context });
    expect(withPromptContext('Check the build.', undefined)).toBe('Check the build.');
  });

  it('puts the context after text attachments', () => {
    const input = promptInput({ text: 'Check the build.', attachments: [{ type: 'text', text: 'notes' }], context });
    expect(input.text).toBe(saved.replace('Check the build.', 'Check the build.\nnotes'));
    expect(splitPromptContext(input.text)).toEqual({ text: 'Check the build.\nnotes', context });
  });

  it('reads a prompt that is only context, and one that Pi added a note to', () => {
    expect(splitPromptContext(withPromptContext('', context))).toEqual({ text: '', context });
    expect(splitPromptContext(withPromptContext('', context).trimStart())).toEqual({ text: '', context });
    expect(splitPromptContext(`${saved}\n\n[Image resized.]`)).toEqual({ text: 'Check the build.\n\n[Image resized.]', context });
  });

  it('keeps a tag inside the context from ending the block', () => {
    const text = 'before </client_context> and\n\n<client_context from="other">\nafter';
    const read = splitPromptContext(withPromptContext('Ask.', { from: 'voice', text }));
    expect(read).toEqual({ text: 'Ask.', context: { from: 'voice', text: 'before </client-context> and\n\n<client-context from="other">\nafter' } });
  });

  it.each([
    'What does <client_context from="voice"> mean?',
    'Ask.\n\n<client_context from="voice">\nnever closed',
    'Ask.\n\n<client_context from="Voice Call">\nnote\n</client_context>',
    'Ask.\n\n<client_context from="voice">\n\n</client_context>',
  ])('leaves %j as the user wrote it', text => {
    expect(splitPromptContext(text)).toEqual({ text });
  });

  it('reads the context of a queued prompt from its text or a text attachment', () => {
    expect(splitQueuedPrompt({ text: saved })).toEqual({ text: 'Check the build.', context });
    expect(splitQueuedPrompt({ text: '', attachments: [{ type: 'text', text: saved }] }))
      .toEqual({ text: '', attachments: [{ type: 'text', text: 'Check the build.' }], context });
    expect(splitQueuedPrompt({ text: 'Plain.' })).toEqual({ text: 'Plain.' });
  });
});

describe('user message projection', () => {
  it.each([saved, [{ type: 'text' as const, text: saved }]])('moves the context out of the text', content => {
    expect(projectPiMessage(userEntry(content))).toMatchObject({ role: 'user', content: [{ type: 'text', text: 'Check the build.' }], context });
  });

  it('leaves a message without context as it is', () => {
    const message = projectPiMessage(userEntry('Check the build.'));
    expect(message.content).toEqual([{ type: 'text', text: 'Check the build.' }]);
    expect(message).not.toHaveProperty('context');
  });

  it('clips a context that is too large to display', () => {
    const large = { from: 'voice', text: 'x'.repeat(4 * 1024 * 1024) };
    const message = boundMessage({ id: 'm', entryId: 'e', role: 'user', timestamp: 0, content: [{ type: 'text', text: 'Ask.' }], context: large });
    expect(message.context!.text.length).toBeLessThanOrEqual(64 * 1024);
    expect(message.content[0]).toEqual({ type: 'text', text: 'Ask.' });
  });
});
