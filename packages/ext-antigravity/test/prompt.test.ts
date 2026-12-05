import type { AssistantMessage, ImageContent, Message, SystemMessage, UserMessage } from '@felan-ai/agent-core';
import { describe, expect, it } from 'vitest';
import { renderConversation, renderNewMessages, systemPromptChange, toolResultText, transcriptFingerprint } from '../src/prompt.js';

type ToolCall = Extract<AssistantMessage['content'][number], { type: 'toolCall' }>;
type ToolResultMessage = Extract<Message, { role: 'toolResult' }>;

const image: ImageContent = { type: 'image', data: 'aW1hZ2U=', mimeType: 'image/png' };
const system: SystemMessage = { role: 'system', content: 'Private instructions', sections: { rules: 'A new rule' }, timestamp: 0 };

function user(content: UserMessage['content']): UserMessage {
  return { role: 'user', content, timestamp: 1 };
}

function assistant(...content: AssistantMessage['content']): AssistantMessage {
  return {
    role: 'assistant', content, api: 'antigravity', provider: 'antigravity', model: 'gemini',
    usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
    stopReason: 'stop', timestamp: 2,
  };
}

function call(overrides: Partial<ToolCall> = {}): ToolCall {
  return { type: 'toolCall', id: 'tool-1', name: 'lookup', arguments: { name: 'an item' }, ...overrides };
}

function result(overrides: Partial<ToolResultMessage> = {}): ToolResultMessage {
  return {
    role: 'toolResult', toolCallId: 'tool-1', toolName: 'lookup',
    content: [{ type: 'text', text: 'Found the item.' }], isError: false, timestamp: 3, ...overrides,
  };
}

function expectTruncated(text: string, original: string, limit: number): void {
  const marker = /\n\[(\d+) characters omitted\]\n/.exec(text);
  if (!marker) throw new Error('Expected an omission marker');

  const head = text.slice(0, marker.index);
  const tail = text.slice(marker.index + marker[0].length);
  expect(text).toHaveLength(limit);
  expect(head.length).toBeGreaterThan(0);
  expect(tail.length).toBeGreaterThan(0);
  expect(head).toBe(original.slice(0, head.length));
  expect(tail).toBe(original.slice(-tail.length));
  expect(Number(marker[1])).toBe(original.length - head.length - tail.length);
}

describe('prompt rendering', () => {
  it.each([renderConversation, renderNewMessages])('%s returns a single user message unchanged', render => {
    expect(render([user('  An exact prompt.\n\n')])).toBe('  An exact prompt.\n\n');
    expect(render([user([{ type: 'text', text: 'first' }, image, { type: 'text', text: 'last' }])]))
      .toBe('first\n[image omitted]\nlast');
  });

  it.each([renderConversation, renderNewMessages])('%s ignores system messages when selecting the current message', render => {
    const onlyUser = user('The first prompt');
    expect(render([system, onlyUser, system])).toBe('The first prompt');

    const history = [onlyUser, assistant({ type: 'text', text: 'Reply' }), user('The next prompt')];
    expect(render([system, ...history.slice(0, 2), system, ...history.slice(2), system])).toBe(render(history));
    expect(render([system])).toBe(render([]));
  });

  it('labels conversation turns in order and leaves out image data and thinking', () => {
    const transcript = [
      user([{ type: 'text', text: 'Look this up.' }, image]),
      assistant({ type: 'thinking', thinking: 'Private reasoning' }),
      assistant({ type: 'text', text: 'I will look it up.' }, call()),
      result({ content: [{ type: 'text', text: 'Found the item.' }, image] }),
      assistant(call({ id: 'tool-2', name: 'read', arguments: { path: 'example.txt' } })),
      result({ toolCallId: 'tool-2', toolName: 'read', isError: true, content: [{ type: 'text', text: 'Access denied.' }] }),
      assistant({ type: 'text', text: 'The file was not readable.' }),
      user('Try another file.'),
    ];
    const entries = [
      '[user]', 'Look this up.', '[image omitted]',
      '[assistant]', 'I will look it up.',
      '[assistant called tool lookup]', '{"name":"an item"}',
      '[tool result lookup]', 'Found the item.', '[image omitted]',
      '[assistant called tool read]', '{"path":"example.txt"}',
      '[tool error read]', 'Access denied.',
      '[assistant]', 'The file was not readable.',
    ];
    const current = '<user_message>\nTry another file.\n</user_message>';

    expect(renderConversation(transcript)).toBe([
      '<conversation_history>', 'Felan replayed the conversation so far as a record of what already happened.',
      ...entries, '</conversation_history>', '', current,
    ].join('\n'));
    expect(renderNewMessages(transcript)).toBe([...entries, current].join('\n'));
  });

  it('continues after replaying a terminal tool result', () => {
    const transcript = [user('Please look it up.'), assistant(call()), result(), system];
    const ending = '[tool result lookup]\nFound the item.';

    expect(renderConversation(transcript).endsWith(`${ending}\n</conversation_history>\n\nContinue from the conversation above.`)).toBe(true);
    expect(renderNewMessages(transcript).endsWith(`${ending}\nContinue from the conversation above.`)).toBe(true);
  });

  it('uses the head and tail of an oversized message and keeps the current user message whole', () => {
    const past = `${'a'.repeat(30_000)}${'b'.repeat(30_000)}`;
    const current = 'c'.repeat(60_000);
    const original = `[user]\n${past}`;
    const transcript = [user(past), user(current)];
    const replay = renderConversation(transcript);
    const delta = renderNewMessages(transcript);
    const currentBlock = `<user_message>\n${current}\n</user_message>`;

    expectTruncated(replay.slice(replay.indexOf('[user]'), replay.indexOf('\n</conversation_history>')), original, 50_000);
    expectTruncated(delta.slice(0, delta.indexOf('\n<user_message>')), original, 50_000);
    expect(replay.endsWith(currentBlock)).toBe(true);
    expect(delta.endsWith(currentBlock)).toBe(true);
  });

  it('removes the oldest rendered messages to fit the history limit', () => {
    const history = Array.from({ length: 14 }, (_, index) => user(`message-${index}: ${'x'.repeat(50_000)}`));
    const transcript = [assistant({ type: 'thinking', thinking: 'Not rendered' }), ...history, user('Current question')];
    const replay = renderConversation(transcript);
    const replayBlock = replay.slice(0, replay.indexOf('\n\n<user_message>'));

    expect(replayBlock.length).toBeLessThanOrEqual(600_000);
    expect(replayBlock).toContain('\n[3 earlier messages omitted]\n[user]\nmessage-3:');
    for (let index = 0; index < 3; index++) expect(replayBlock).not.toContain(`message-${index}:`);
    for (let index = 3; index < history.length; index++) expect(replayBlock).toContain(`message-${index}:`);
    expect(renderNewMessages(transcript)).toContain('message-0:');
  });

  it('returns a plain continuation for an empty delta', () => {
    expect(renderNewMessages([])).toBe('Continue.');
  });
});

describe('toolResultText', () => {
  it('joins text blocks, preserves blank lines, and substitutes a marker for images', () => {
    const content: ToolResultMessage['content'] = [
      { type: 'text', text: 'first' }, { type: 'text', text: '' }, image, { type: 'text', text: 'last' },
    ];
    expect(toolResultText(result({ content, isError: true }))).toBe('first\n\n[image omitted]\nlast');
    expect(toolResultText(result({ content: [image] }))).toBe('[image omitted]');
  });

  it('supplies a placeholder for absent output but preserves whitespace', () => {
    expect(toolResultText(result({ content: [] }))).toBe('(no output)');
    expect(toolResultText(result({ content: [{ type: 'text', text: '' }, { type: 'text', text: '' }] }))).toBe('(no output)');
    expect(toolResultText(result({ content: [{ type: 'text', text: ' ' }] }))).toBe(' ');
  });

  it('reports the exact omitted count for an oversized MCP reply', () => {
    const text = `${'a'.repeat(110_000)}${'b'.repeat(110_000)}`;
    expectTruncated(toolResultText(result({ content: [{ type: 'text', text }] })), text, 200_000);
  });
});

describe('transcriptFingerprint', () => {
  const question = user('Find the item.');
  const text = { type: 'text', text: 'I will look.' } as const;
  const toolCall = call({ arguments: { other: [{ b: 2, a: 1 }, 'end'], name: 'an item' } });
  const reply = assistant(text, toolCall);
  const output = result();
  const transcript = [question, reply, output];

  it('has a defined SHA-256 digest for empty and system-only transcripts', () => {
    const empty = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855';
    expect(transcriptFingerprint([])).toBe(empty);
    expect(transcriptFingerprint([system])).toBe(empty);
    expect(transcriptFingerprint([system, question, reply, system, output, system])).toBe(transcriptFingerprint(transcript));
  });

  it('ignores argument key order, timestamps, usage and other response metadata', () => {
    const reordered = call({ arguments: { name: 'an item', other: [{ a: 1, b: 2 }, 'end'] } });
    const newUsage = { ...reply.usage, input: 100, cost: { ...reply.usage.cost, total: 0.02 } };
    const persisted: Message[] = [
      { ...question, content: [{ type: 'text', text: 'Find the item.' }], timestamp: 10 },
      {
        ...reply, content: [{ type: 'thinking', thinking: 'Thinking' }, text, reordered],
        timestamp: 20, provider: 'another-provider', model: 'another-model', api: 'other-api', usage: newUsage, stopReason: 'toolUse',
      },
      { ...output, timestamp: 30, usage: newUsage, details: { elapsed: 2 } },
    ];
    expect(transcriptFingerprint(persisted)).toBe(transcriptFingerprint(transcript));
  });

  it.each<{ field: string; changed: Message[] }>([
    { field: 'message order', changed: [question, output, reply] },
    { field: 'role', changed: [assistant({ type: 'text', text: 'Find the item.' }), reply, output] },
    { field: 'user text', changed: [user('Another question'), reply, output] },
    { field: 'assistant text', changed: [question, assistant({ ...text, text: 'New text' }, toolCall), output] },
    { field: 'assistant block order', changed: [question, assistant(toolCall, text), output] },
    { field: 'tool call id', changed: [question, assistant(text, { ...toolCall, id: 'tool-2' }), output] },
    { field: 'tool call name', changed: [question, assistant(text, { ...toolCall, name: 'read' }), output] },
    { field: 'tool arguments', changed: [question, assistant(text, { ...toolCall, arguments: { name: 'a new item' } }), output] },
    { field: 'tool argument array order', changed: [question, assistant(text, call({ arguments: { name: 'an item', other: ['end', { b: 2, a: 1 }] } })), output] },
    { field: 'tool result call id', changed: [question, reply, result({ toolCallId: 'tool-2' })] },
    { field: 'tool result name', changed: [question, reply, result({ toolName: 'read' })] },
    { field: 'tool result status', changed: [question, reply, result({ isError: true })] },
    { field: 'tool result text', changed: [question, reply, result({ content: [{ type: 'text', text: 'Nothing found.' }] })] },
  ])('changes when $field changes', ({ changed }) => {
    expect(transcriptFingerprint(changed)).not.toBe(transcriptFingerprint(transcript));
  });

  it('hashes text omitted from the MCP reply', () => {
    const edge = 'x'.repeat(110_000);
    const resultWithMiddle = (middle: string) => result({ content: [{ type: 'text', text: edge + middle + edge }] });
    const a = resultWithMiddle('a');
    const b = resultWithMiddle('b');
    expect(toolResultText(a)).toBe(toolResultText(b));
    expect(transcriptFingerprint([a])).not.toBe(transcriptFingerprint([b]));
  });
});

describe('systemPromptChange', () => {
  function updateText(previous: string, current: string): string {
    const change = systemPromptChange(previous, current);
    if (change.kind !== 'update') throw new Error(`Expected an update, got ${change.kind}`);
    return change.text;
  }

  it('returns same for equal prompts', () => {
    expect(systemPromptChange('Same\nPrompt', 'Same\nPrompt')).toEqual({ kind: 'same' });
    expect(systemPromptChange('', '')).toEqual({ kind: 'same' });
  });

  it('replaces a middle section with up to two context lines on each side', () => {
    const old = 'Earlier\nSection header\nFirst line\nOld line\nLast line\nFooter\nLater';
    const current = old.replace('Old line', 'New line');
    expect(updateText(old, current)).toBe([
      'Felan changed part of your system instructions.',
      'The following text replaces the earlier version of this section.',
      '<system_instructions_update>', 'Section header', 'First line', 'New line', 'Last line', 'Footer', '</system_instructions_update>',
    ].join('\n'));
  });

  it('inserts lines between unchanged lines', () => {
    expect(updateText('Header\nFooter', 'Header\nNew rule\nFooter'))
      .toContain('<system_instructions_update>\nHeader\nNew rule\nFooter\n</system_instructions_update>');
    expect(updateText('', 'New rule'))
      .toContain('<system_instructions_update>\nNew rule\n</system_instructions_update>');
  });

  it('marks only deleted text as removed and identifies its unchanged context', () => {
    expect(updateText('Earlier\nHeader\nRemove this\nFooter\nLater', 'Earlier\nHeader\nFooter\nLater')).toBe([
      'Felan changed part of your system instructions.',
      'The following section was removed.',
      '<removed_system_instructions>', 'Remove this', '</removed_system_instructions>',
      'Unchanged lines before the removed section:', 'Earlier', 'Header',
      'Unchanged lines after the removed section:', 'Footer', 'Later',
    ].join('\n'));
    expect(updateText('Remove this', '')).toContain('<removed_system_instructions>\nRemove this\n</removed_system_instructions>');
  });

  it('handles a change at the first line', () => {
    expect(updateText('Old\nSecond\nThird\nFourth', 'New\nSecond\nThird\nFourth'))
      .toContain('<system_instructions_update>\nNew\nSecond\nThird\n</system_instructions_update>');
  });

  it('handles a change at the last line', () => {
    expect(updateText('First\nSecond\nThird\nOld', 'First\nSecond\nThird\nNew'))
      .toContain('<system_instructions_update>\nSecond\nThird\nNew\n</system_instructions_update>');
  });

  it('accepts a changed region at the limit', () => {
    expect(updateText('a'.repeat(4_000), 'b'.repeat(4_000))).toContain('b'.repeat(4_000));
  });

  it.each([
    ['old region', 'x'.repeat(4_001), 'new'],
    ['new region', 'old', 'x'.repeat(4_001)],
    ['region with unchanged context', `${'x'.repeat(4_000)}\nold`, `${'x'.repeat(4_000)}\nnew`],
  ])('rebuilds when the %s is too large', (_region, previous, current) => {
    expect(systemPromptChange(previous, current)).toEqual({ kind: 'rebuild' });
  });
});
