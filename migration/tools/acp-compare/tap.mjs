import { appendFileSync } from 'node:fs';
import { StringDecoder } from 'node:string_decoder';
import { paths } from './isolation.mjs';

let count = 0;
export function tap(socket, side) {
  const decoder = new StringDecoder('utf8');
  let connection, pending = '';
  function capture(chunk, encoding) {
    pending += decoder.write(typeof chunk === 'string' ? Buffer.from(chunk, encoding) : chunk);
    let start = 0;
    for (let end; (end = pending.indexOf('\n', start)) !== -1; start = end + 1) {
      connection ??= `cli${++count}`;
      appendFileSync(paths.frames, `{"connection":"${connection}","frame":${pending.slice(start, end)}}\n`, { mode: 0o600 });
    }
    pending = pending.slice(start);
  }
  if (side === 'incoming') socket.prependListener('data', capture);
  else {
    const write = socket.write;
    socket.write = function (chunk, ...args) {
      capture(chunk, typeof args[0] === 'string' ? args[0] : undefined);
      return write.call(this, chunk, ...args);
    };
  }
}
