import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { asRecord } from './lines.js';

const LOGIN_FIELDS = ['authMethod', 'apiProvider', 'email', 'orgId', 'subscriptionType', 'planTier'];
const ACCOUNT_FIELDS = ['accountUuid', 'organizationUuid', 'organizationType', 'organizationRateLimitTier', 'userRateLimitTier', 'seatTier'];
const CREDENTIAL_VARIABLES = ['CLAUDE_CODE_OAUTH_TOKEN', 'ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN'];

const LOGIN_REUSE_MS = 10 * 60_000;

let lastLogin: { key: string; login: string; at: number } | undefined;

export function forgetClaudeCodeLogin(): void { lastLogin = undefined; }

export class ClaudeCodeSignedOutError extends Error {
  constructor() {
    super('Claude Code is not signed in. Run `claude`, sign in, then run `/reload` in Felan.');
  }
}

/** The account Claude Code recorded at sign-in, which `claude auth status` also reports. Other login methods have none. */
async function recordedAccount(env: NodeJS.ProcessEnv): Promise<unknown[] | undefined> {
  try {
    const state = asRecord(JSON.parse(await readFile(join(env.CLAUDE_CONFIG_DIR || env.HOME || homedir(), '.claude.json'), 'utf8')));
    const account = asRecord(state?.oauthAccount);
    return typeof account?.accountUuid === 'string' ? ACCOUNT_FIELDS.map(field => account[field] ?? null) : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Identifies the login Claude Code would use, without exposing its credentials. A signed-out Claude Code still lists
 * its base models, so the model list cannot tell. Returns undefined when Claude Code does not report its login.
 * Every session asks, and `claude auth status` takes over 100 ms, so a signed-in answer is reused while the recorded
 * account and the credential variables stay the same. The time limit covers a sign-out that leaves the record in place.
 */
export async function claudeCodeLogin(path: string, env: NodeJS.ProcessEnv): Promise<string | undefined> {
  const credentials = CREDENTIAL_VARIABLES.map(name => env[name] ?? null);
  const account = await recordedAccount(env);
  const key = account && createHash('sha256').update(JSON.stringify([path, account, credentials])).digest('hex');
  if (key && lastLogin?.key === key && Date.now() - lastLogin.at < LOGIN_REUSE_MS) return lastLogin.login;
  // A signed-out Claude Code reports its status and exits with code 1.
  const stdout = await new Promise<string>(resolve => {
    execFile(path, ['auth', 'status'], { cwd: tmpdir(), env, timeout: 5_000, killSignal: 'SIGKILL', maxBuffer: 64 * 1024 },
      (_error, output) => resolve(output));
  });
  let status: Record<string, unknown> | undefined;
  try { status = asRecord(JSON.parse(stdout)); } catch { return undefined; }
  if (typeof status?.loggedIn !== 'boolean') return undefined;
  if (!status.loggedIn) throw new ClaudeCodeSignedOutError();
  const login = createHash('sha256').update(JSON.stringify([LOGIN_FIELDS.map(field => status[field] ?? null), credentials])).digest('hex');
  if (key) lastLogin = { key, login, at: Date.now() };
  return login;
}
