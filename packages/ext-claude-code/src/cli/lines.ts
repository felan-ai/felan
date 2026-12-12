import type { Readable } from 'node:stream';

export function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

export function readLines(stream: Readable, maxBytes: number, receive: (line: string) => void): void {
  let parts: Buffer[] = [];
  let size = 0;
  stream.once('end', () => {
    if (size > 0) receive(Buffer.concat(parts, size).toString('utf8'));
  });
  stream.once('close', () => { parts = []; });
  stream.on('data', (chunk: Buffer) => {
    for (let offset = 0; offset < chunk.length && !stream.destroyed;) {
      const newline = chunk.indexOf(10, offset);
      const part = chunk.subarray(offset, newline === -1 ? chunk.length : newline);
      size += part.length;
      if (size > maxBytes) {
        stream.destroy(new Error('JSON line exceeded the size limit'));
        return;
      }
      if (newline === -1) {
        parts.push(part);
        return;
      }
      const line = parts.length ? Buffer.concat([...parts, part], size) : part;
      size = 0;
      parts = [];
      offset = newline + 1;
      receive(line.toString('utf8'));
    }
  });
}
