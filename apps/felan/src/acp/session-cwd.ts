import { realpath } from 'node:fs/promises';
import { relative } from 'node:path';

/** The daemon stores canonical folders, while clients may send a path that runs through a symlink. */
export async function isSessionCwd(sessionCwd: string, cwd: string): Promise<boolean> {
  if (!relative(sessionCwd, cwd)) return true;
  const canonical = await realpath(cwd).catch(() => cwd);
  return !relative(sessionCwd, canonical);
}
