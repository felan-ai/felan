import assert from 'node:assert/strict';
import { execFileSync, execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:https';
import { once } from 'node:events';
import { join } from 'node:path';
import { promisify } from 'node:util';

const run = promisify(execFile);
const [dir, binary, backend] = process.argv.slice(2);
assert(['native', 'rustls'].includes(backend), 'Expected native or rustls');
const ca = join(dir, 'ca.pem'), key = join(dir, 'server.key'), cert = join(dir, 'server.pem');
const env = { HOME: dir, TMPDIR: dir, PATH: '/usr/bin:/bin', LC_ALL: 'C' };
const openssl = (...args) => execFileSync('openssl', args, { cwd: dir, env, stdio: 'pipe', timeout: 10_000 });
openssl('req', '-sha256', '-new', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
  '-pkeyopt', 'ec_param_enc:named_curve', '-nodes',
  '-keyout', 'ca.key', '-out', ca, '-days', '1', '-subj', '/CN=Felan ephemeral test CA',
  '-addext', 'basicConstraints=critical,CA:TRUE');
openssl('req', '-sha256', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1',
  '-pkeyopt', 'ec_param_enc:named_curve', '-nodes',
  '-keyout', key, '-out', 'server.csr', '-subj', '/CN=127.0.0.1');
writeFileSync(join(dir, 'server-ext.cnf'), 'subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n');
openssl('x509', '-sha256', '-req', '-in', 'server.csr', '-CA', ca, '-CAkey', 'ca.key', '-CAcreateserial', '-days', '1',
  '-out', cert, '-extfile', 'server-ext.cnf');
const caDir = join(dir, 'roots');
mkdirSync(caDir);
copyFileSync(ca, join(caDir, 'ca.pem'));
const noRoots = join(dir, 'no-roots.pem');
writeFileSync(noRoots, '');

let httpsRequests = 0;
let upgrades = 0;
const server = createServer({ cert: readFileSync(cert), key: readFileSync(key) }, (_req, res) => {
  httpsRequests++;
  res.end('felan\n');
});
const sockets = new Set();
server.on('connection', socket => {
  sockets.add(socket);
  socket.on('close', () => sockets.delete(socket));
});
server.on('upgrade', (req, socket) => {
  upgrades++;
  socket.on('error', () => socket.destroy());
  const accept = createHash('sha1')
    .update(`${req.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
  socket.end(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const original = `
const url = process.argv[1];
const expected = process.argv[2];
let accepted;
if (url.startsWith('https:')) {
  accepted = await fetch(url).then(async response => (await response.text()) === 'felan\\n', error => {
    if (expected === 'accept') throw error;
    return false;
  });
} else {
  const socket = new WebSocket(url);
  accepted = await new Promise(resolve => {
    socket.addEventListener('open', () => { socket.close(); resolve(true); }, { once: true });
    socket.addEventListener('error', () => resolve(false), { once: true });
  });
}
if (accepted !== (expected === 'accept')) throw Error('Node did not ' + expected + ' the test CA');
`;
try {
  let count = 0;
  let nodeCount = 0;
  for (const scheme of ['https', 'wss']) {
    const url = `${scheme}://127.0.0.1:${server.address().port}/`;
    const before = () => scheme === 'https' ? httpsRequests : upgrades;
    const test = async (label, mode, extraEnv) => {
      const previous = before();
      await run(binary, [url, mode], { env: { ...env, ...extraEnv }, timeout: 10_000 });
      assert.equal(before() - previous, mode === 'accept' ? 1 : 0);
      console.log(`${scheme} ${label}: ${mode}`);
      count++;
    };
    for (const [mode, extraEnv] of [['reject', {}], ['accept', { NODE_EXTRA_CA_CERTS: ca }]]) {
      const previous = before();
      await run(process.execPath, ['--input-type=module', '-e', original, url, mode],
        { env: { ...env, ...extraEnv }, timeout: 10_000 });
      assert.equal(before() - previous, mode === 'accept' ? 1 : 0);
      nodeCount++;
    }
    await test('default trust', 'reject');
    await test('NODE_EXTRA_CA_CERTS', 'accept', { NODE_EXTRA_CA_CERTS: ca });
    if (backend === 'rustls') {
      await test('SSL_CERT_FILE', 'accept', { SSL_CERT_FILE: ca });
      await test('SSL_CERT_DIR', 'accept', { SSL_CERT_DIR: caDir });
      // A system without a certificate bundle: the client is still built, and the handshake fails.
      await test('no certificate at all', 'reject', { SSL_CERT_FILE: noRoots });
    }
  }
  console.log(`Node trust reference: ${nodeCount} checks passed`);
  console.log(`TLS probe: ${count} checks passed`);
} finally {
  for (const socket of sockets) socket.destroy();
  await new Promise((resolve) => server.close(resolve));
}
