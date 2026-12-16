import { once } from 'node:events';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { isIP } from 'node:net';
import { gzipSync } from 'node:zlib';

const dist = new URL('../../../../original/packages/ext-web-access/dist/', import.meta.url);
if (!['ssrf.js', 'http.js', 'url.js'].every((name) => existsSync(new URL(name, dist)))) {
  console.error('Skipping network recording: the built ext-web-access dist is missing.');
  process.exit(0);
}
const { endpointSsrfSettings, fetchRemoteUrl, ssrfSettings, validateRemoteUrl } = await import(new URL('ssrf.js', dist));
const { combinedSignal, readResponseBytes, readResponseText, readJsonResponse } = await import(new URL('http.js', dist));
const { canonicalUrlKey } = await import(new URL('url.js', dist));
const cases = JSON.parse(readFileSync(new URL('cases.json', import.meta.url), 'utf8'));
const capture = async (call) => {
  try { return { ok: await call() }; }
  catch (error) { return { error: error.message }; }
};

const headerNames = ['authorization', 'proxy-authorization', 'cookie', 'x-api-key', 'x-subscription-token', 'chatgpt-account-id', 'cf-access-secret', 'accept'];
const headers = Object.fromEntries(headerNames.map((name) => [name, `fixture-${name}`]));
headers.host = 'untrusted.test';
const gzip = gzipSync(Buffer.alloc(1024, 97));
const requests = [];
const server = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  requests.push({
    host: req.headers.host.replace(`:${port}`, ':PORT'),
    path: req.url,
    method: req.method,
    body: Buffer.concat(chunks).toString('utf8'),
    headers: Object.fromEntries(headerNames.map((name) => [name, req.headers[name] ?? null])),
  });
  if (req.url.startsWith('/redirect/')) {
    res.writeHead(Number(req.url.split('/')[2]), { Location: `http://redirect.test:${port}/echo#fragment` }).end();
    return;
  }
  const redirects = {
    '/same': [302, '/echo'],
    '/private': [302, `http://private.test:${port}/echo`],
    '/loop': [302, '/loop'],
    '/bad-location': [302, 'http://['],
    '/not-redirect': [300, '/echo'],
  };
  if (req.url in redirects) {
    const [status, Location] = redirects[req.url];
    res.writeHead(status, { Location }).end();
    return;
  }
  switch (req.url) {
    case '/no-location': res.writeHead(302).end(); break;
    case '/body/exact': res.write(Buffer.from([1, 2])); res.end(Buffer.from([3, 4])); break;
    case '/body/overflow': res.write(Buffer.from([1, 2, 3])); res.end(Buffer.from([4, 5])); break;
    case '/body/gzip': res.writeHead(200, { 'Content-Encoding': 'gzip' }).end(gzip); break;
    case '/body/lossy': res.end(Buffer.from([0xef, 0xbb, 0xbf, 0x61, 0xff])); break;
    case '/body/json': res.end('\ufeff{"pass":true}'); break;
    case '/body/invalid-json': res.end('{'); break;
    default: res.end('done');
  }
});

server.listen(0, '127.0.0.1');
await once(server, 'listening');
const { port } = server.address();
try {
  const canonical = cases.canonical.map(canonicalUrlKey);
  const settings = await Promise.all(cases.settings.map((config) => capture(() => ssrfSettings(config))));
  const validation = await Promise.all(cases.validation.map(async ({ url, config = {}, answers, lookupError }) => {
    const lookups = [];
    const result = await capture(async () => (await validateRemoteUrl(url, ssrfSettings(config), {
      lookup: async (hostname) => {
        lookups.push(hostname);
        if (lookupError) throw new Error(lookupError);
        if (!answers) throw new Error('unexpected lookup');
        return answers.map((address) => ({ address, family: isIP(address) }));
      },
    })).toString());
    return { ...result, lookups };
  }));
  const normalize = (value) => value.replaceAll(`:${port}`, ':PORT');
  const transport = [];
  for (const test of cases.requests) {
    requests.length = 0;
    const lookups = [];
    const outcome = await capture(async () => {
      const settings = ssrfSettings({
        ssrf: { allowRanges: ['127.0.0.1'] },
        fetchContent: { domainPolicy: { allow: test.domains } },
      });
      const method = test.method ?? 'GET';
      const signal = combinedSignal(undefined, 30_000);
      const response = await fetchRemoteUrl(`http://fetch.test.:${port}${test.path}`, {
        method, headers, signal,
        ...(method === 'POST' || method === 'PUT' ? { body: 'fixture body' } : {}),
      }, settings, {
        allowCrossOriginRedirects: !test.sameOriginOnly,
        lookup: async (hostname) => {
          lookups.push(hostname);
          if (!['fetch.test', 'redirect.test', 'private.test'].includes(hostname)) throw new Error('unexpected lookup');
          return [{ address: hostname === 'private.test' ? '127.0.0.2' : '127.0.0.1', family: 4 }];
        },
      });
      return { status: response.status, url: normalize(response.url), text: await readResponseText(response, 100, signal) };
    });
    if ('error' in outcome) outcome.error = normalize(outcome.error);
    transport.push({ ...outcome, lookups, requests: [...requests] });
  }
  const bodySettings = endpointSsrfSettings({ ssrf: { allowRanges: ['127.0.0.1'] }, fetchContent: { domainPolicy: { deny: ['127.0.0.1'] } } });
  const bodies = [];
  for (const { path, limit, type } of cases.bodies) {
    bodies.push(await capture(async () => {
      const signal = combinedSignal(undefined, 30_000);
      const response = await fetchRemoteUrl(`http://127.0.0.1:${port}${path}`, { signal }, bodySettings);
      if (type === 'bytes') return [...await readResponseBytes(response, limit, signal)];
      if (type === 'json') return readJsonResponse(response, limit, 'Fixture', signal);
      return readResponseText(response, limit, signal);
    }));
  }
  const caller = new AbortController();
  caller.abort();
  const timeout = AbortSignal.timeout(1);
  const keepAlive = setTimeout(() => {}, 1_000);
  await once(timeout, 'abort');
  clearTimeout(keepAlive);
  const output = `${JSON.stringify({ canonical, settings, validation, transport, bodies, gzip: [...gzip], cancelled: caller.signal.reason.message, timedOut: timeout.reason.message }, null, 2)}\n`;
  if (process.argv.includes('--write')) writeFileSync(new URL('recorded.json', import.meta.url), output);
  else process.stdout.write(output);
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
