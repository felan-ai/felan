import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';

const dist = new URL('../../../../original/packages/ext-web-access/dist/', import.meta.url);
let extractContent, fetchWithConcurrency, findContentMatches, mergeContentMatches, MARKITDOWN_PDF_EVENT;
try {
  ({ extractContent, fetchWithConcurrency } = await import(new URL('extract.js', dist)));
  ({ findContentMatches, mergeContentMatches } = await import(new URL('content-find.js', dist)));
  ({ MARKITDOWN_PDF_EVENT } = await import(new URL('pdf-service.js', dist)));
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error;
  console.error('Skipping live extraction oracle: built TypeScript or its dependencies are missing.');
  process.exit(0);
}

const pageCases = JSON.parse(await readFile(new URL('cases.json', import.meta.url), 'utf8'));
const medium = 'x'.repeat(400);
const matchCases = [
  [`prefix ${'x'.repeat(200)} Alpha\n evidence ALPHA suffix`, ['alpha']],
  ['Use findContentMatches(value) and a.b, not axb.', ['findContentMatches(value)', 'missing.*term', '']],
  ['foo bar, FOO_bar, foo-bar, foo.bar, foo/bar, foo:bar; not foo+bar or xfoo bar or foo barista', ['foo_bar']],
  ['Use foo-bar. Set foo-bar: value; reject xfoo-bar and foo-bar-baz.', ['foo-bar']],
  ['Read /foo/bar/ but reject x/foo/bar and /foo/bar/baz.', ['foo/bar']],
  ['web-access web access; web_access-policy web-access policy; xfoo bar, foo barista, foo+bar, foo-bar-baz, foo_bar_baz, foo bar', ['web access', 'web-access policy', 'foo-bar']],
  ['a-'.repeat(39) + 'a ' + 'a '.repeat(10_000), ['a-'.repeat(39) + 'a']],
  [`${'a'.repeat(170)} alpha ${'b'.repeat(10)} beta ${'c'.repeat(400)}`, ['alpha', 'beta']],
  [`${medium} alpha ${medium} alpha ${medium}`, ['alpha', 'ALPHA']],
  [Array.from({ length: 20 }, (_, i) => `term ${i.toString().padStart(2, '0')} ${'x'.repeat(290)}`).join(''), ['term']],
  ['a'.repeat(1_000), ['a']],
  ['prefix K K ſ s Straße STRASSE ς Σ é É ç 中文。中文：文 ½:文 x/½:文', ['k','s','σ','é','½:文']],
  ['x/a-a-a a__a a_________a a a a     a a  a a‐a \u0345a-a a-a\u0345', ['a-a']],
  ['😀'.repeat(82) + '前 target\u0085\uFEFF\u2029evidence ' + '𐐀'.repeat(90), ['target']],
];

async function listen(handler) {
  const server = createServer(handler);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return [server, `http://127.0.0.1:${server.address().port}`];
}

function send(req, res, route, other) {
  if (route.stall) return;
  if (route.disconnect) return req.socket.destroy();
  if (route.type !== undefined) res.setHeader('content-type', route.type);
  if (route.location) res.setHeader('location', route.location.replace('$OTHER', other));
  const body = route.hex !== undefined
    ? Buffer.from(route.hex, 'hex')
    : Buffer.from((route.prefix ?? '') + (route.body ?? '').repeat(route.repeat ?? 1) + (route.suffix ?? ''));
  res.writeHead(route.status ?? 200, route.chunked ? { 'transfer-encoding': 'chunked' } : { 'content-length': route.length ?? body.length });
  res.end(body);
}

function project(page, origin) {
  const { url, title, content, error = null, contentType, converter, truncated, llmsTxtReplacement } = page;
  return {
    url: url.replace(origin, '$ORIGIN'), title,
    content: content.length < 5000 ? content : {
      utf16: content.length, bytes: Buffer.byteLength(content), start: content.slice(0, 60), end: content.slice(-60),
      sha256: createHash('sha256').update(content).digest('hex'),
    },
    error, contentType, converter, truncated, llmsTxtReplacement,
  };
}

async function recordPage(test, probe, pdf) {
  const paths = [], foreign = [], pdfBytes = [];
  const [other, otherOrigin] = await listen((req, res) => {
    foreign.push(req.url);
    send(req, res, test.routes[req.url] ?? { status: 404 }, '');
  });
  const [server, origin] = await listen((req, res) => {
    paths.push(req.url);
    send(req, res, (req.url === '/llms.txt' && probe) || test.routes[req.url] || { status: 404 }, otherOrigin);
  });
  try {
    const config = { ssrf: { allowRanges: ['127.0.0.1/32'] } };
    if (test.maximumMB !== undefined) config.pdf = { maxSizeMB: test.maximumMB };
    const events = { emit(channel, request) {
      assert.equal(channel, MARKITDOWN_PDF_EVENT);
      assert.equal(request.version, 1);
      assert.ok(request.claim());
      assert.ok(!request.claim());
      pdfBytes.push(Buffer.from(request.bytes).toString());
      if (pdf === 'success') {
        request.respond(Promise.resolve({ markdown: '[Page 1]\nFirst page evidence', converter: 'MarkItDown', version: '1.0.0', cacheHit: false }));
      } else if (pdf !== 'missing') {
        request.respond(Promise.reject(new Error(`${pdf}: PRIVATE_TOKEN`)));
      }
    } };
    const options = { ignoreLlmsTxt: test.ignore, llmsTxtProbes: new Map() };
    const results = await fetchWithConcurrency(test.urls.map(path => origin + path), 3,
      url => extractContent(url, config, events, undefined, probe?.stall ? 1000 : undefined, options));
    return { pages: results.map(page => project(page, origin)), paths: paths.sort(), foreign: foreign.sort(), pdfBytes: pdfBytes.sort() };
  } finally {
    server.closeAllConnections();
    other.closeAllConnections();
    server.close();
    other.close();
  }
}

const rows = [];
for (const test of pageCases) {
  for (const [probeIndex, probe] of (test.probes ?? [undefined]).entries()) {
    for (const pdf of test.pdfCases ?? [test.pdf ?? 'missing']) {
      const { name } = test;
      rows.push({ name, probeIndex, pdf, expected: await recordPage(test, probe, pdf) });
    }
  }
}
for (const [content, queries] of matchCases) {
  const matches = findContentMatches(content, queries);
  rows.push({ content, queries, expected: [
    matches.reduce((total, match) => total + match.matchCount, 0),
    matches.some(match => match.truncated),
    mergeContentMatches(content, matches),
  ] });
}
const recording = rows.map(row => JSON.stringify(row)).join('\n') + '\n';
const target = new URL('recorded.jsonl', import.meta.url);
if (process.argv.includes('--record')) {
  await writeFile(target, recording);
} else {
  assert.equal(recording, await readFile(target, 'utf8'));
}
console.log(`Checked ${rows.length} extraction and passage cases against TypeScript.`);
