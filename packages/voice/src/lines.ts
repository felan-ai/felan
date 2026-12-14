import type { Readable } from 'node:stream';

export function readLines(
  stream: Readable,
  limit: number,
  onLine: (line: Buffer) => void,
  onOversized?: () => void,
): void {
  const buffer = Buffer.allocUnsafe(limit);
  let length = 0;
  let dropping = false;
  stream.on('data', (chunk: Buffer) => {
    let offset = 0;
    while (offset < chunk.length) {
      const newline = chunk.indexOf(0x0a, offset);
      const end = newline === -1 ? chunk.length : newline;
      if (!dropping) {
        if (length + end - offset > limit) {
          dropping = true;
          length = 0;
          onOversized?.();
        } else {
          length += chunk.copy(buffer, length, offset, end);
        }
      }
      if (newline === -1) return;
      if (!dropping) onLine(buffer.subarray(0, length));
      length = 0;
      dropping = false;
      offset = newline + 1;
    }
  });
  stream.once('end', () => {
    if (length > 0) onLine(buffer.subarray(0, length));
  });
}
