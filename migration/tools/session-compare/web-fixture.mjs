import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { setTimeout as sleep } from 'node:timers/promises';

export const webOrigin = 'http://127.0.0.1:41081';
const html = body => ['text/html; charset=utf-8', `<!doctype html><html><head><title>Fixture page</title></head><body><article><p>${body}</p></article></body></html>`];
const routes = {
  html: { '/page': html('A violet bicycle is parked at the station.') },
  llms: {
    '/page': html('A bicycle is mentioned on the HTML page.'),
    '/llms.txt': ['text/plain; charset=utf-8', '# Fixture page\n\nA violet bicycle is listed in the text index.\n'],
  },
  pdf: { '/file.pdf': ['application/pdf', '%PDF-1.4\n% Fixture bytes for the MarkItDown stub\n%%EOF\n'] },
  search: {
    '/search?q=violet+bicycle&format=json': ['application/json', JSON.stringify({
      results: [{ title: 'Violet bicycle', url: `${webOrigin}/page`, content: 'A loopback search result.' }],
    })],
  },
};

export async function webFixture(kind, runs = 1, beforeResponse) {
  assert(Object.hasOwn(routes, kind), 'Unknown web fixture');
  const expected = routes[kind], visits = [];
  let failure;
  const server = createServer((req, res) => {
    void serve(req, res).catch(error => {
      failure ??= error;
      res.destroy();
    });
  });
  async function serve(req, res) {
    visits.push([req.method, req.url]);
    const response = Object.hasOwn(expected, req.url) && expected[req.url];
    if (!response || req.method !== 'GET') return res.writeHead(404).end();
    if (kind === 'search') await sleep(100);
    if (beforeResponse) await beforeResponse(res);
    if (res.destroyed) return;
    const [type, body] = response;
    res.writeHead(200, { 'content-type': type }).end(body);
  }
  const origin = new URL(webOrigin);
  server.listen(Number(origin.port), origin.hostname);
  await once(server, 'listening');
  return {
    verify() {
      if (failure) throw failure;
      assert.deepEqual(visits.sort(), Object.keys(expected).flatMap(path => Array.from({ length: runs }, () => ['GET', path])).sort());
    },
    close() {
      server.close();
      server.closeAllConnections();
    },
  };
}
