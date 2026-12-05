import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { connect } from 'node:net';

export async function proxyFixture(origin, serve, onTunnel) {
  const target = new URL(origin);
  assert.equal(target.hostname, '127.0.0.1');
  const tunnels = new Set();
  let requests = 0, failure;
  const proxy = createServer((req, res) => {
    void (async () => {
      const url = new URL(req.url);
      assert.equal(url.origin, target.origin);
      assert(!url.username && !url.password);
      requests++;
      req.url = url.pathname + url.search;
      await serve(req, res);
    })().catch(error => { failure ??= error; res.destroy(); });
  });
  proxy.on('connect', (req, downstream, head) => {
    if (req.url !== target.host) {
      failure ??= Error('Proxy CONNECT must target the scripted provider');
      downstream.destroy();
      return;
    }
    requests++;
    const upstream = connect(Number(target.port), target.hostname);
    for (const [socket, peer] of [[upstream, downstream], [downstream, upstream]]) {
      tunnels.add(socket);
      socket.on('error', () => peer.destroy());
      socket.on('close', () => { tunnels.delete(socket); peer.destroy(); });
    }
    upstream.once('connect', () => {
      onTunnel?.(upstream.localPort);
      downstream.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      if (head.length) upstream.write(head);
      downstream.pipe(upstream).pipe(downstream);
    });
  });
  proxy.listen(0, '127.0.0.1');
  await once(proxy, 'listening');
  return {
    url: `http://127.0.0.1:${proxy.address().port}`,
    verify() {
      if (failure) throw failure;
      assert.equal(requests, 1, 'Expected one request through the configured HTTP proxy');
    },
    close() {
      proxy.close();
      proxy.closeAllConnections();
      for (const socket of tunnels) socket.destroy();
    },
  };
}
