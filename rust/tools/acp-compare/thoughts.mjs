import { once } from 'node:events';
import { createServer, request } from 'node:http';
import { join } from 'node:path';
import { readFileSync, writeFileSync } from 'node:fs';
import { StringDecoder } from 'node:string_decoder';
import { Transform, pipeline } from 'node:stream';

const marker = '[fixture-thought]';
export const thought = (text, after) => ({ text: marker + text, ...(after && { after }) });

function reasoningLine(line) {
  if (!line.startsWith('data: {') || !line.includes(marker)) return line;
  const packet = JSON.parse(line.slice(6));
  const delta = packet.choices[0].delta;
  if (delta.content?.startsWith(marker)) {
    delta.reasoning_content = delta.content.slice(marker.length);
    delete delta.content;
  }
  return 'data: ' + JSON.stringify(packet);
}

// The shared provider emits text and tool calls only. Change the marked text deltas into reasoning deltas.
export async function thoughtProxy(agent) {
  const file = join(agent, 'models.json');
  const config = JSON.parse(readFileSync(file, 'utf8'));
  const model = config.providers.m1;
  const upstream = new URL(model.baseUrl);
  const server = createServer((incoming, outgoing) => {
    if (incoming.method !== 'POST' || incoming.url !== '/v1/chat/completions') {
      outgoing.writeHead(404).end();
      return;
    }
    const client = request(new URL('/v1/chat/completions', upstream), { method: incoming.method, headers: incoming.headers }, response => {
      outgoing.writeHead(response.statusCode, response.headers);
      let pending = '';
      const decoder = new StringDecoder('utf8');
      const transform = new Transform({
        transform(chunk, _encoding, done) {
          try {
            const lines = (pending + decoder.write(chunk)).split('\n');
            pending = lines.pop();
            done(null, lines.map(line => reasoningLine(line) + '\n').join(''));
          } catch (error) { done(error); }
        },
        flush(done) { done(null, pending + decoder.end()); },
      });
      pipeline(response, transform, outgoing, () => {});
    });
    client.on('error', () => outgoing.destroy());
    outgoing.on('close', () => client.destroy());
    incoming.pipe(client);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const port = server.address().port;
  const close = () => { server.close(); server.closeAllConnections(); };
  try {
    model.baseUrl = `http://127.0.0.1:${port}/v1`;
    writeFileSync(file, JSON.stringify(config));
  } catch (error) {
    close();
    throw error;
  }
  return { port, close };
}
