import { createHash } from 'node:crypto';
import { closeSync, mkdirSync, openSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { canonical, digest, sessionLabel } from './canonical.mjs';

export function viewPath(dir, session, view) {
  return join(dir, 'views', digest(`${session}\0${view}`) + '.jsonl');
}

export function capture(dir) {
  mkdirSync(join(dir, 'views'), { mode: 0o700, recursive: true });
  const index = openSync(join(dir, 'digests.jsonl'), 'w', 0o600);
  return {
    view(id, view) {
      const session = sessionLabel(id);
      const fd = openSync(viewPath(dir, session, view), 'wx', 0o600);
      const hash = createHash('sha256').update('[');
      let count = 0;
      const names = new Map();
      return {
        add(value) {
          const json = JSON.stringify(canonical(value, 'view', undefined, names));
          if (count++) hash.update(',');
          hash.update(json);
          writeSync(fd, `${json}\n`);
        },
        close() {
          closeSync(fd);
          writeSync(index, `${JSON.stringify({ session, view, count, sha256: hash.update(']').digest('hex') })}\n`);
        },
      };
    },
    close() { closeSync(index); },
  };
}
