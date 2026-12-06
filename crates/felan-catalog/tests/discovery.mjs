import { createServer } from 'node:http';
import { writeFile } from 'node:fs/promises';
import { ai, core, inReferenceEnvironment } from '../scripts/reference.mjs';

await inReferenceEnvironment(async () => {
  const { withRemoteCatalog, withPersonalizedCatalog } = await import(new URL('remote-catalog-provider.js', core));
  const { personalizeOpenRouterCatalog } = await import(new URL('providers/openrouter.js', ai));
  const { radiusProvider } = await import(new URL('providers/radius.js', ai));
  const now = 1800000000000;
  Date.now = () => now;
  const local = Date.parse('Thu, 01 Jan 2026 00:00:00 GMT');
  const newer = 'Thu, 01 Jan 2030 00:00:00 GMT';
  const gatewayConfig = {
    baseUrl: 'https://fixture.invalid/v1',
    models: [null, { id: 'm', name: 'chat', cost: {}, contextWindow: 12, maxTokens: 10, input: ['text', 'extra'], reasoning: false }, { id: 'bad' }],
    decision: [{ id: 'd', name: 'decision', cost: {}, contextWindow: 3, input: ['text'] }],
    images: [{ id: 'i', name: 'image', cost: {}, input: ['image', 'other'], output: ['audio', 'image'] }, { id: 'no-image', name: '', cost: {}, input: [], output: [] }],
  };
  const model = { type: 'chat', id: 'first', provider: 'untrusted', name: 'remote', input: ['text'], contextWindow: 99, maxTokens: 10, cost: { input: 5 } };
  const shard = [{ ...model }, { ...model, type: 'image' }, { ...model, type: 'classifier', id: 'second' }, { id: 'skip', type: 'video' }, { id: 'skip', type: null }, null, {}];
  const directImage = { ...model, id: 'first-image', type: 'image', api: 'openrouter-images' };
  const chatImage = { ...model, id: 'second-image', type: 'image', api: 'openrouter-chat-images' };
  const apiKey = { type: 'api_key', key: 'synthetic-key' };
  const oauth = { type: 'oauth', access: 'synthetic-access' };
  let requests = [], responses = [];
  const server = createServer((req, res) => {
    const { accept, authorization, 'if-none-match': etag, 'user-agent': userAgent } = req.headers;
    requests.push({ path: req.url, accept, authorization, etag, ...(userAgent.startsWith('pi/') ? { userAgent } : {}) });
    const { status, body, headers } = responses[requests.length - 1] ?? { status: 500 };
    res.writeHead(status, headers);
    res.end(typeof body === 'string' ? body : body === undefined ? undefined : JSON.stringify(body));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  try {
    const catalog = (body, modified = newer) => ({ status: 200, body, headers: { 'last-modified': modified, etag: '"next"' } });
    const cases = [];
    for (const [kind, name, input, replies] of [
      ['remote', 'new array shard after a retry', {}, [{ status: 503 }, catalog(shard)]],
      ['remote', 'new catalog object', {}, [catalog({ models: shard })]],
      ['remote', 'old keyed shard saved but hidden', {}, [catalog({ first: model }, 'Wed, 01 Jan 2025 00:00:00 GMT')]],
      ['remote', 'invalid date', {}, [catalog(shard, 'not a date')]],
      ['remote', 'invalid body', {}, [catalog(false)]],
      ['remote', 'recent cached overlay', { recent: true }, []],
      ['remote', 'forced check of recent cached overlay', { recent: true, force: true }, [{ status: 304 }]],
      ['remote', 'missing keeps the restored overlay active', { recent: true, force: true }, [{ status: 404 }]],
      ['remote', 'unsupported stores a negative result', {}, [{ status: 501 }]],
      ['remote', 'transient failure retains the validator', { recent: true, force: true }, [{ status: 503 }, { status: 503 }, { status: 503 }]],
      ['remote', 'no conditional request without a body', { empty: true, force: true }, [catalog(shard)]],
      ['openrouter', 'personal prices, limits and model types', { credential: oauth }, [catalog(shard), { status: 200, body: { data: [
        null, { id: 2 }, { id: 'unknown' }, { id: 'first', context_length: 5, top_provider: { context_length: 0, max_completion_tokens: 3 }, pricing: {
          prompt: '0.000002USD', completion: -1, input_cache_read: '0.0000023456787', overrides: [{ min_prompt_tokens: 123, completion: 0.000003 }, { min_prompt_tokens: 777, utc_days: ['mon'] }, { prompt: 1 }],
        } },
      ] } }]],
      ['openrouter', 'provider proxy has no personalization', { credential: apiKey, recent: true }, [{ status: 404 }, { status: 404 }]],
      ['openrouter', 'key rejected by catalog endpoint', { credential: apiKey }, [{ status: 501 }, { status: 401 }]],
      ['openrouter', 'personal model list can be empty', { credential: apiKey }, [{ status: 404 }, { status: 200, body: { data: [] } }]],
      ['openrouter', 'invalid personal list leaves cached models', { credential: apiKey, recent: true }, [catalog(shard), { status: 200, body: { data: null } }]],
      ['openrouter', 'anonymous personalization uses just the shard', {}, [catalog(shard)]],
      ['openrouter', 'shard failure skips personalization', { credential: oauth }, [{ status: 418 }]],
      ['openrouter', 'failed refresh restores a legacy image API', { cachedImage: directImage }, [{ status: 418 }]],
      ['openrouter', 'newer legacy shard relabels the image API', {}, [catalog([directImage])]],
      ['openrouter', 'newer mixed shard keeps both image APIs', {}, [catalog([directImage, chatImage])]],
      ['openrouter', 'newer chat image shard keeps the new API', {}, [catalog([chatImage])]],
      ['openrouter', 'older legacy shard does not override the baseline', {}, [catalog([directImage], 'Wed, 01 Jan 2025 00:00:00 GMT')]],
      ['radius', 'OAuth chat classifier and image discovery', { credential: oauth }, [{ status: 200, body: gatewayConfig }]],
      ['radius', 'API key with empty replacement', { credential: apiKey, recent: true }, [{ status: 200, body: { baseUrl: gatewayConfig.baseUrl, models: [] } }]],
      ['radius', 'invalid config leaves stored models', { credential: apiKey, recent: true }, [{ status: 200, body: { models: [] } }]],
      ['radius', 'HTTP error carries a trimmed body', { credential: apiKey }, [{ status: 401, body: '  not allowed  \n' }]],
      ['radius', 'unauthenticated provider phase', {}, [{ status: 200, body: gatewayConfig }]],
    ]) {
      responses = replies;
      requests = [];
      const id = kind === 'remote' ? 'deepseek' : kind === 'radius' ? 'radius-alias' : 'openrouter';
      const baseline = kind === 'radius' ? [] : [{ ...model, provider: id, name: 'baseline' }];
      const stored = input.cachedImage ? { models: [{ ...input.cachedImage, provider: id }] }
        : input.recent || input.empty ? { models: input.empty ? [] : [{ ...model, provider: id, name: 'cached' }], lastModified: Date.parse(newer), checkedAt: now - 1, etag: '"cached"' } : undefined;
      const base = { id, getModels: () => baseline, getAllModels: () => baseline };
      const provider = kind === 'remote' ? withRemoteCatalog(base, origin, local)
        : kind === 'openrouter' ? withPersonalizedCatalog(base, personalizeOpenRouterCatalog, origin, local)
        : radiusProvider({ id, gateway: `${origin}/ignored-path/` });
      let persist, error;
      try {
        await provider.refreshModels({ allowNetwork: true, signal: new AbortController().signal,
          baseUrl: `${origin}/api/v1/`, stored, credential: input.credential, force: input.force,
          publish: async publication => { persist = publication.persist ?? persist; publication.update?.(); return true; } });
      } catch (e) {
        error = e.message.replaceAll(origin, '{origin}');
      }
      cases.push({ kind, name, id, baseline, stored, input, replies, requests, models: provider.getAllModels(), persist, error });
    }
    const output = `{"now":${now},"local":${local},"cases":[\n${cases.map(c => JSON.stringify(c)).join(',\n')}\n]}\n`;
    if (process.argv.includes('--write')) {
      await writeFile(new URL('discovery.json', import.meta.url), output, { flag: 'wx' });
    } else {
      process.stdout.write(output);
    }
  } finally {
    await new Promise(resolve => server.close(resolve));
  }
});
