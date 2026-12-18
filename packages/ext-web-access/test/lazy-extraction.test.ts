import type { FelanExtensionAPI } from '@felan-ai/agent-core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('node:dns/promises', () => ({
  lookup: vi.fn(async () => [{ address: '93.184.216.34', family: 4 }]),
}));

vi.mock('undici', async (importOriginal) => ({
  ...await importOriginal<typeof import('undici')>(),
  fetch: (...args: Parameters<typeof globalThis.fetch>) => globalThis.fetch(...args),
}));

const HTML_LIBRARIES = ['@mozilla/readability', 'linkedom', 'turndown'] as const;
const HTML = '<!doctype html><html><head><title>Docs</title></head><body><article><h1>Guide</h1><p>Hello <a href="https://docs.example/link">reader</a>. This paragraph contains enough useful prose for readable article extraction.</p></article></body></html>';

describe('lazy HTML extraction', () => {
  beforeEach(() => {
    vi.resetModules();
  });

  afterEach(() => {
    for (const name of HTML_LIBRARIES) vi.doUnmock(name);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('imports the extension entry without loading HTML libraries, then extracts HTML', async () => {
    const loaded: string[] = [];
    for (const name of HTML_LIBRARIES) {
      vi.doMock(name, async (importOriginal) => {
        loaded.push(name);
        return importOriginal();
      });
    }

    const tool = await createContentTool();
    expect(loaded).toEqual([]);

    mockResponse('plain text evidence', 'text/plain');
    const text = await tool.execute('text', {
      urls: ['https://docs.example/notes.txt'],
      findText: ['plain text evidence'],
    });
    expect(text.content[0].text).toContain('plain text evidence');
    expect(loaded).toEqual([]);

    mockResponse(HTML, 'text/html');
    for (const callId of ['first', 'second']) {
      const result = await tool.execute(callId, {
        urls: ['https://docs.example/guide'],
        findText: ['reader'],
        ignoreLlmsTxt: true,
      });
      expect(result.content[0].text).toContain('# Guide');
      expect(result.content[0].text).toContain('[reader](https://docs.example/link)');
    }
    expect(loaded.sort()).toEqual([...HTML_LIBRARIES].sort());
  });

  it('returns an import failure as a page error and retries on the next call', async () => {
    const failedImport = vi.fn(() => { throw new Error('HTML parser unavailable'); });
    vi.doMock('linkedom', failedImport);
    const tool = await createContentTool();
    mockResponse(HTML, 'text/html');
    const params = {
      urls: ['https://docs.example/guide'],
      findText: ['reader'],
      ignoreLlmsTxt: true,
    };

    const failed = await tool.execute('failed', params);
    expect(failed.content[0].text).toContain('"status":"error"');
    expect(failed.content[0].text).toContain('"error":');
    expect(failed.details.matchCount).toBe(0);
    expect(failedImport).toHaveBeenCalledOnce();

    // The failed attempt leaves its other two imports in flight. Vitest evaluates an empty module when a second import of a
    // module it unmocked earlier overlaps the first, so the retry must start after those imports settle.
    await vi.dynamicImportSettled();

    const retriedImport = vi.fn((importOriginal: () => Promise<unknown>) => importOriginal());
    vi.doMock('linkedom', retriedImport);
    const retried = await tool.execute('retried', params);
    expect(retried.content[0].text).toContain('"status":"ok"');
    expect(retried.content[0].text).toContain('[reader](https://docs.example/link)');
    expect(retriedImport).toHaveBeenCalledOnce();
  });

  it('preserves caller cancellation while HTML libraries load', async () => {
    let started!: () => void;
    let finish!: () => void;
    const importing = new Promise<void>((resolve) => { started = resolve; });
    const released = new Promise<void>((resolve) => { finish = resolve; });
    vi.doMock('linkedom', async (importOriginal) => {
      started();
      await released;
      return importOriginal();
    });
    const tool = await createContentTool();
    mockResponse(HTML, 'text/html');
    const controller = new AbortController();
    const reason = new Error('caller cancelled HTML extraction');
    const execution = tool.execute('cancelled', {
      urls: ['https://docs.example/guide'],
      findText: ['reader'],
      ignoreLlmsTxt: true,
    }, controller.signal);
    await importing;
    controller.abort(reason);
    finish();

    await expect(execution).rejects.toBe(reason);
  });
});

async function createContentTool() {
  const { default: extension } = await import('../src/index.js');
  const tools = new Map<string, any>();
  await extension({
    config: {},
    registerTool: (tool: any) => tools.set(tool.name, tool),
    events: { emit: vi.fn(), on: vi.fn(() => () => undefined) },
  } as unknown as FelanExtensionAPI);
  return tools.get('fetch_content');
}

function mockResponse(body: string, contentType: string): void {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(body, {
    headers: { 'content-type': contentType },
  })));
}
