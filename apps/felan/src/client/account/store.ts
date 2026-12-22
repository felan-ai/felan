import { randomUUID } from 'node:crypto';
import { lstat, mkdir, open, readFile, realpath, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { Type, type Static } from 'typebox';
import type { LocalFileLock } from '@felan-ai/daemon/provider';
import { ClientSignInGrantSchema, parseSchema } from '@felan-ai/session-protocol';
import { replaceFile } from '../../file-replace.js';
import { apiOrigin } from './api.js';
import { FelanAccountError } from './error.js';

const { device, user, accessToken, expiresAt, refreshToken } = ClientSignInGrantSchema.properties;
const SignInFileSchema = Type.Object({
  version: Type.Literal(1), device: Type.Object(device.properties, { additionalProperties: false }),
  signIn: Type.Optional(Type.Object({
    apiUrl: Type.String({ minLength: 1, maxLength: 2048 }), user: Type.Object(user.properties, { additionalProperties: false }),
    accessToken, expiresAt, refreshToken,
  }, { additionalProperties: false })),
}, { additionalProperties: false });

export type SignInFile = Static<typeof SignInFileSchema>;
export type StoredSignIn = NonNullable<SignInFile['signIn']>;

function parseFile(value: unknown): SignInFile {
  const file = parseSchema(SignInFileSchema, value);
  if (file.signIn && apiOrigin(file.signIn.apiUrl) !== file.signIn.apiUrl) throw new FelanAccountError('unavailable');
  return file;
}

export class AccountStore {
  constructor(private readonly agentDir: string) {}

  async read(): Promise<SignInFile | undefined> {
    try {
      const path = join(this.agentDir, 'sign-in.json');
      const info = await lstat(path);
      if (!info.isFile() || info.size > 32_768) return;
      return parseFile(JSON.parse(await readFile(path, 'utf8')));
    } catch { return undefined; }
  }

  async locked<T>(operation: (file: SignInFile, lock: LocalFileLock) => Promise<T>): Promise<T> {
    try {
      await mkdir(this.agentDir, { recursive: true, mode: 0o700 });
      const path = join(await realpath(this.agentDir), 'sign-in.json');
      const { acquireLocalFileLock } = await import('@felan-ai/daemon/provider');
      const lock = await acquireLocalFileLock(path, { realpath: false, retries: { retries: 160, factor: 1, minTimeout: 100, maxTimeout: 100 } });
      try {
        lock.throwIfCompromised();
        const stored = await this.read();
        const file = stored ?? { version: 1, device: { id: randomUUID() } };
        if (!stored) await this.write(file, lock);
        return await operation(file, lock);
      } finally { await lock.release(); }
    } catch (error) {
      if (error instanceof FelanAccountError) throw error;
      throw new FelanAccountError('unavailable', (error as NodeJS.ErrnoException | undefined)?.code);
    }
  }

  async write(file: SignInFile, lock: LocalFileLock, signal?: AbortSignal): Promise<void> {
    const data = JSON.stringify(parseFile(file));
    const path = join(this.agentDir, 'sign-in.json');
    const temporary = `${path}.${randomUUID()}.tmp`;
    try {
      const handle = await open(temporary, 'wx', 0o600);
      try { await handle.writeFile(`${data}\n`, 'utf8'); }
      finally { await handle.close(); }
      await replaceFile(temporary, path, { beforeRename: () => {
        lock.throwIfCompromised();
        if (signal?.aborted) throw new FelanAccountError('cancelled');
      } });
    } finally { await rm(temporary, { force: true }).catch(() => {}); }
  }
}
