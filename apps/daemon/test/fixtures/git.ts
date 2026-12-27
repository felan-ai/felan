import { execFile } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { promisify } from 'node:util';
import { afterAll } from 'vitest';

const exec = promisify(execFile);
// Git for Windows cannot read the null device as a configuration file, so the tests point Git at an empty file.
const configDirectory = mkdtempSync(join(tmpdir(), 'felan-git-config-'));
const emptyConfig = join(configDirectory, 'gitconfig');
writeFileSync(emptyConfig, '');
afterAll(() => rmSync(configDirectory, { recursive: true, force: true }));

/** Runs Git without the person's or the machine's configuration. */
export async function git(cwd: string, ...args: string[]): Promise<string> {
  const { stdout } = await exec('git', args, {
    cwd, timeout: 30_000, maxBuffer: 1024 * 1024,
    env: { ...process.env, LC_ALL: 'C', GIT_CONFIG_GLOBAL: emptyConfig, GIT_CONFIG_NOSYSTEM: '1' },
  });
  return stdout.trimEnd();
}
