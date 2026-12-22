import type { ContentBlock } from '@agentclientprotocol/sdk/unstable';
import type { SessionSnapshot } from '@felan-ai/session-protocol';
import { describe, expect, it } from 'vitest';
import { availableCommands, resolveCommand } from '../src/acp/commands.js';
import { prepareAcpPrompt } from '../src/acp/prompt.js';

const catalog: SessionSnapshot['catalog'] = {
  tools: [], models: [], commands: [
    { name: 'review', description: 'Review a change', source: 'extension', kind: 'extension' },
    { name: 'skill:guide', description: 'Read the guide', source: 'guide', kind: 'skill' },
    { name: '/usr', description: ' ', source: 'extension', kind: 'extension' },
  ],
};
const image = { type: 'image', data: 'AA==', mimeType: 'image/png' } as const;
const resource = { type: 'resource_link', name: 'Guide', uri: 'file:///guide' } as const;
const text = (value: string): ContentBlock => ({ type: 'text', text: value });

async function resolve(content: readonly ContentBlock[], currentCatalog = catalog) {
  return resolveCommand(content, await prepareAcpPrompt(content), currentCatalog);
}

describe('availableCommands', () => {
  it('lists catalog entries with slash-free names, descriptions and hints, then adds compact', () => {
    expect(availableCommands(catalog)).toEqual([
      { name: 'review', description: 'Review a change', input: { hint: 'Optional arguments' } },
      { name: 'skill:guide', description: 'Read the guide', input: { hint: 'Optional arguments' } },
      { name: 'usr', description: 'Run command /usr', input: { hint: 'Optional arguments' } },
      { name: 'compact', description: 'Compact the session context', input: { hint: 'Optional compaction instructions' } },
    ]);
  });

  it('does not add the built-in when a catalog command already owns the name', async () => {
    const currentCatalog: SessionSnapshot['catalog'] = { ...catalog, commands: [
      { name: 'compact', description: 'Compact an extension cache', source: 'extension', kind: 'extension' },
    ] };
    expect(availableCommands(currentCatalog)).toEqual([
      { name: 'compact', description: 'Compact an extension cache', input: { hint: 'Optional arguments' } },
    ]);
    expect(await resolve([text('/compact cache')], currentCatalog)).toEqual({ kind: 'invoke', name: 'compact', arguments: 'cache' });
  });
});

describe('resolveCommand', () => {
  it.each(['/unknown argument', '/usr/bin/env', '/review/comment', '/review.more', '/review-other', ' /review', '/'])
    ('treats %j as an ordinary prompt', async value => {
      expect(await resolve([text(value)])).toBeUndefined();
    });

  it('only reads the first content block for the command', async () => {
    expect(await resolve([resource, text('/review')])).toBeUndefined();
    expect(await resolve([image, text('/review')])).toBeUndefined();
    expect(await resolve([text(' '), text('/review')])).toBeUndefined();
  });

  it('takes arguments after a newline and across later blocks', async () => {
    expect(await resolve([text('/review\n  first '), text('second'), resource])).toEqual({
      kind: 'invoke', name: 'review', arguments: 'first \nsecond\nResource link: Guide\nURI: file:///guide',
    });
    expect(await resolve([text('/review'), text(' argument in another block ')])).toEqual({
      kind: 'invoke', name: 'review', arguments: 'argument in another block',
    });
  });

  it('passes images to skills', async () => {
    expect(await resolve([text('/skill:guide look at this'), image])).toEqual({
      kind: 'invoke', name: 'skill:guide', arguments: 'look at this', attachments: [image],
    });
  });

  it('preserves the exact daemon catalog name in the invocation', async () => {
    expect(await resolve([text('/usr')])).toEqual({ kind: 'invoke', name: '/usr', arguments: '' });
  });

  it.each([
    ['/review', 'Extension commands do not accept images'],
    ['/compact', 'The /compact command does not accept images'],
  ])('rejects images for %s', async (command, message) => {
    await expect(resolve([text(command), image])).rejects.toMatchObject({
      code: -32602, message: expect.stringContaining(message),
    });
  });

  it('returns compact instructions only when supplied', async () => {
    expect(await resolve([text('/compact')])).toEqual({ kind: 'compact' });
    expect(await resolve([text('/compact \n\t')])).toEqual({ kind: 'compact' });
    expect(await resolve([text('/compact\n keep constraints '), text(' and results ')])).toEqual({
      kind: 'compact', instructions: 'keep constraints \n and results',
    });
  });
});
