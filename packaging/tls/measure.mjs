import assert from 'node:assert/strict';
import { execFileSync, execFile } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:https';
import { once } from 'node:events';
import { join } from 'node:path';
import { promisify } from 'node:util';

const run = promisify(execFile);
const [dir, ...binaries] = process.argv.slice(2);
const ca = join(dir, 'ca.pem'), key = join(dir, 'server.key'), cert = join(dir, 'server.pem');
const env = { HOME: dir, TMPDIR: dir, PATH: '/usr/bin:/bin', LC_ALL: 'C' };
const openssl = (...args) => execFileSync('openssl', args, { cwd: dir, env, stdio: 'pipe' });
openssl('req', '-new', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-noenc',
  '-keyout', 'ca.key', '-out', ca, '-days', '1', '-subj', '/CN=Felan ephemeral test CA',
  '-addext', 'basicConstraints=critical,CA:TRUE');
openssl('req', '-new', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-noenc',
  '-keyout', key, '-out', 'server.csr', '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1');
openssl('x509', '-req', '-in', 'server.csr', '-CA', ca, '-CAkey', 'ca.key', '-CAcreateserial', '-days', '1',
  '-out', cert, '-copy_extensions', 'copy');

const server = createServer({ cert: readFileSync(cert), key: readFileSync(key) }, (_req, res) => res.end('felan\n'));
const accepts = new Map(), handshakes = [];
server.on('connection', (sock) => {
  const port = sock.remotePort;
  accepts.set(port, performance.now());
  sock.on('close', () => accepts.delete(port));
});
server.on('secureConnection', (sock) => {
  const start = accepts.get(sock.remotePort);
  assert.notEqual(start, undefined);
  handshakes.push(performance.now() - start);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const url = `https://127.0.0.1:${server.address().port}/`;
const median = (data) => [...data].sort((a, b) => a - b)[Math.floor(data.length / 2)];
try {
  for (const binary of binaries) {
    const rejected = await run(binary, [url, 'reject', '1'], { env });
    assert.equal(rejected.stdout, 'Rejected unknown CA\n');
    for (const mode of ['fresh', 'reuse']) {
      handshakes.length = 0;
      const { stdout } = await run(binary, [url, mode, '31'], { env: { ...env, SSL_CERT_FILE: ca } });
      const times = stdout.trim().split('\n').map(Number);
      assert.equal(times.length, 31);
      assert(times.every((ms) => Number.isFinite(ms) && ms > 0));
      assert.equal(handshakes.length, mode === 'fresh' ? 31 : 1);
      console.log(JSON.stringify({ binary, mode, requests: times.length, handshakes: handshakes.length,
        requestMedianMs: median(mode === 'reuse' ? times.slice(1) : times), handshakeMedianMs: median(handshakes),
        rejectsUntrusted: true, acceptsSslCertFile: true }));
    }
  }
} finally {
  await new Promise((resolve) => server.close(resolve));
}
