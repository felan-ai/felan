import { once } from 'node:events';
import { WebSocketServer } from 'ws';

export async function listenBrowserStream(frame: string) {
  const server = new WebSocketServer({ host: '127.0.0.1', port: 0 });
  const received: string[] = [];
  const urls: (string | undefined)[] = [];
  server.on('connection', (socket, request) => {
    urls.push(request.url);
    socket.on('message', data => received.push(data.toString()));
    socket.send(frame);
  });
  await once(server, 'listening');
  const address = server.address();
  if (!address || typeof address === 'string') throw new Error('Expected a TCP server address.');
  return {
    port: address.port, received, urls,
    async close() {
      for (const socket of server.clients) socket.terminate();
      await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    },
  };
}
