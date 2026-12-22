import type { ContentBlock } from '@agentclientprotocol/sdk/unstable';
import { encodeFrame, LIMITS, validateBase64 } from '@felan-ai/session-protocol';
import { randomBytes } from 'node:crypto';
import { crc32, deflateSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
import { prepareAcpPrompt } from '../src/acp/prompt.js';
import { AcpSessionRegistry } from '../src/acp/session-registry.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const imageBudget = 2 * 1024 * 1024;

describe('prepareAcpPrompt', () => {
  it('keeps text and resource links in order without passing metadata to the model', async () => {
    expect(await prepareAcpPrompt([
      { type: 'text', text: ' first' },
      {
        type: 'resource_link', name: 'Guide', uri: 'file:///workspace/GUIDE.md',
        description: 'Project guide', title: 'Documentation', mimeType: 'text/markdown', size: 1024,
        _meta: { ignored: true },
      },
      { type: 'text', text: 'last ' },
    ])).toEqual({ text: 'first\nResource link: Guide\nURI: file:///workspace/GUIDE.md\nDescription: Project guide\nlast' });
  });

  it('uses a longer fence without changing the resource contents and labels the URI on one line', async () => {
    const text = '  <item>&amp;</item>\r\n````````\nfinish\n';
    const prepared = await prepareAcpPrompt([
      { type: 'text', text: 'before' },
      { type: 'resource', resource: {
        uri: 'file:///guide\r\n\u2028.md', text,
      } },
      { type: 'text', text: 'after' },
    ]);
    expect(prepared.text).toBe([
      'before',
      'Embedded resource: file:///guide%0D%0A%E2%80%A8.md',
      '`````````',
      text,
      '`````````',
      'after',
    ].join('\n'));
  });

  it.each(['image/png', 'image/jpeg', 'image/gif', 'image/webp'])('accepts a prompt containing only a %s image', async mimeType => {
    const image = { type: 'image', data: 'AA==', mimeType } as const;
    expect(await prepareAcpPrompt([{ ...image, uri: 'file:///source', _meta: { ignored: true } }])).toEqual({ text: '', attachments: [image] });
  });

  it('keeps images in attachment order without inserting them into the text', async () => {
    const first = { type: 'image', data: 'AA==', mimeType: 'image/png' } as const;
    const second = { type: 'image', data: 'AQ==', mimeType: 'image/webp' } as const;
    expect(await prepareAcpPrompt([first, { type: 'text', text: 'one' }, second, { type: 'text', text: 'two' }])).toEqual({
      text: 'one\ntwo', attachments: [first, second],
    });
  });

  it.each<[string, ContentBlock, string]>([
    ['audio', { type: 'audio', data: 'AA==', mimeType: 'audio/wav' }, 'Unsupported prompt content type: audio'],
    ['embedded blob', { type: 'resource', resource: { blob: 'AA==', uri: 'file:///blob' } }, 'embedded blobs are not supported'],
    ['SVG', { type: 'image', data: 'AA==', mimeType: 'image/svg+xml' }, 'Unsupported prompt image MIME type'],
    ['empty image data', { type: 'image', data: '', mimeType: 'image/png' }, 'base64 data must not be empty'],
    ['malformed base64', { type: 'image', data: 'AA**', mimeType: 'image/png' }, 'Invalid base64 data'],
    ['noncanonical base64', { type: 'image', data: 'AB==', mimeType: 'image/png' }, 'Invalid base64 data'],
    ['text with NUL', { type: 'text', text: 'x\0y' }, 'Prompt text block must not contain NUL bytes'],
  ])('rejects %s as invalid params', async (_label, block, message) => {
    await expect(prepareAcpPrompt([block])).rejects.toMatchObject({ code: -32602, message: expect.stringContaining(message) });
  });

  it('rejects empty or whitespace-only prompts', async () => {
    await expect(prepareAcpPrompt([])).rejects.toThrow('Prompt must contain text, a resource or an image');
    await expect(prepareAcpPrompt([{ type: 'text', text: '\n \t' }])).rejects.toThrow('Prompt must contain text, a resource or an image');
  });

  it('keeps the existing block, resource field and serialized payload bounds', async () => {
    await expect(prepareAcpPrompt(Array.from({ length: 129 }, () => ({ type: 'text', text: 'x' }))))
      .rejects.toThrow('Prompt contains too many content blocks');
    await expect(prepareAcpPrompt([{ type: 'text', text: '€'.repeat(22_000) }]))
      .rejects.toThrow('Prompt text block exceeds the maximum encoded size');
    await expect(prepareAcpPrompt([{ type: 'resource_link', name: 'name', uri: 'file:///path', title: 'x'.repeat(16 * 1024 + 1) }]))
      .rejects.toThrow('Resource title exceeds the maximum encoded size');
    await expect(prepareAcpPrompt([{ type: 'text', text: 'small', _meta: { padding: 'x'.repeat(512 * 1024) } }]))
      .rejects.toThrow('Prompt payload exceeds the maximum encoded size');
  });

  it('counts text separators toward the total text limit', async () => {
    const block = { type: 'text', text: 'x'.repeat(64 * 1024) } as const;
    const prepared = await prepareAcpPrompt([block, block, block, { ...block, text: block.text.slice(3) }]);
    expect(prepared.text).toHaveLength(256 * 1024);
    await expect(prepareAcpPrompt([block, block, block, block])).rejects.toThrow('Prompt exceeds the maximum encoded size');
  });

  it('links oversized file resources without counting their text toward the serialized limit', async () => {
    const content = [1, 2, 3].map(index => embeddedResource(`file:///large-${index}`, 'x'.repeat(200 * 1024)));
    const prepared = await prepareAcpPrompt(content);
    expect(prepared.text).toBe([1, 2, 3].map(index => `Resource link: file:///large-${index} (agent can read this file)`).join('\n'));
  });

  it('reserves text budget for the user and links files that do not fit inline', async () => {
    const fileText = 'x'.repeat(64 * 1024);
    const content = [1, 2, 3, 4].map(index => embeddedResource(`file:///file-${index}`, fileText));
    const userText = 'y'.repeat(64 * 1024);
    const prepared = await prepareAcpPrompt([...content, { type: 'text', text: userText }]);
    expect(prepared.text).toBe([
      `Embedded resource: file:///file-1\n\`\`\`\n${fileText}\n\`\`\``,
      `Embedded resource: file:///file-2\n\`\`\`\n${fileText}\n\`\`\``,
      'Resource link: file:///file-3 (agent can read this file)',
      'Resource link: file:///file-4 (agent can read this file)',
      userText,
    ].join('\n'));
  });

  it('rejects non-file resources that exceed an individual or total text limit', async () => {
    await expect(prepareAcpPrompt([embeddedResource('https://example.test/large', 'x'.repeat(200 * 1024))]))
      .rejects.toThrow('Embedded resource text exceeds the maximum encoded size');
    const inBounds = embeddedResource('https://example.test/resource', 'x'.repeat(64 * 1024));
    await expect(prepareAcpPrompt([inBounds, inBounds, inBounds, inBounds]))
      .rejects.toThrow('Prompt exceeds the maximum encoded size');
  });

  it('passes images that fit the budget unchanged and leaves room for the rest of the daemon request', async () => {
    const image = { type: 'image', data: 'AAAA'.repeat(256 * 1024), mimeType: 'image/png' } as const;
    const text = { type: 'text', text: 'x'.repeat(64 * 1024) } as const;
    const params = await prepareAcpPrompt([text, text, text, image, image]);
    expect(params.attachments).toEqual([image, image]);
    expect(encodeFrame({ v: 1, id: 'request', session: 'session', op: 'prompt', params }).byteLength)
      .toBeLessThan(LIMITS.unsentBytes);
    await expect(prepareAcpPrompt([{ ...image, _meta: { padding: 'x'.repeat(512 * 1024) } }]))
      .rejects.toThrow('Prompt payload exceeds the maximum encoded size');
  });

  it('resizes noisy PNGs that exceed the shared budget and leaves smaller images unchanged', async () => {
    const data = noisyPng(1600, 950).toString('base64');
    expect(data.length).toBeGreaterThan(imageBudget);
    const large = { type: 'image', mimeType: 'image/png', data } as const;
    const small = { type: 'image', mimeType: 'image/gif', data: 'AA==' } as const;
    const { attachments } = await prepareAcpPrompt([large, small, large]);
    expect(attachments).toHaveLength(3);
    expect(attachments![1]).toEqual(small);
    const sizes = attachments!.map(attachment => {
      if (attachment.type !== 'image') throw new Error('Expected only images');
      expect(validateBase64(attachment.data)).toBeGreaterThan(0);
      return attachment.data.length;
    });
    expect(sizes[0]).toBeLessThanOrEqual(imageBudget / 2);
    expect(sizes.reduce((a, b) => a + b)).toBeLessThanOrEqual(imageBudget);
  });

  it('reports an image the worker cannot resize', async () => {
    await expect(prepareAcpPrompt([{ type: 'image', mimeType: 'image/png', data: 'A'.repeat(imageBudget + 4) }]))
      .rejects.toMatchObject({ code: -32602, message: expect.stringContaining('Prompt image 1 could not be resized') });
  });

  it('caps raw image input before resizing', async () => {
    await expect(prepareAcpPrompt([{ type: 'image', mimeType: 'image/png', data: 'A'.repeat(32 * 1024 * 1024 + 4) }]))
      .rejects.toThrow('Prompt images exceed the maximum input base64 size');
  });

  it('rejects a second prompt before the first finishes preparing', async () => {
    const fixture = await acpDaemonFixture();
    const registry = new AcpSessionRegistry({ createClient: fixture.createClient });
    const sessionId = fixture.root.sessionId;
    try {
      await registry.loadSession({ sessionId, cwd: fixture.cwd, mcpServers: [] }, fixture.editor);
      const first = registry.prompt({ sessionId, prompt: [{ type: 'text', text: 'first' }] }, fixture.editor);
      const second = registry.prompt({ sessionId, prompt: [{ type: 'text', text: 'second' }] }, fixture.editor);
      const outcomes = await Promise.allSettled([first, second]);
      expect(outcomes).toEqual([
        { status: 'fulfilled', value: { stopReason: 'end_turn' } },
        { status: 'rejected', reason: expect.objectContaining({
          code: -32600, message: expect.stringContaining('Only one prompt may run per session'),
        }) },
      ]);
    } finally {
      await registry.dispose();
      await fixture.dispose();
    }
  });
});

function embeddedResource(uri: string, text: string): ContentBlock {
  return { type: 'resource', resource: { uri, text } };
}

function noisyPng(width: number, height: number): Buffer {
  const stride = 3 * width;
  const pixels = randomBytes(stride * height);
  const rows = Buffer.alloc((stride + 1) * height);
  for (let row = 0; row < height; row++) pixels.copy(rows, row * (stride + 1) + 1, row * stride, (row + 1) * stride);
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'),
    pngChunk('IHDR', header), pngChunk('IDAT', deflateSync(rows)), pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function pngChunk(type: string, data: Buffer): Buffer {
  const chunk = Buffer.alloc(12 + data.length);
  chunk.writeUInt32BE(data.length, 0);
  chunk.write(type, 4, 'ascii');
  data.copy(chunk, 8);
  chunk.writeUInt32BE(crc32(chunk.subarray(4, -4)), chunk.length - 4);
  return chunk;
}
