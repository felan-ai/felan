import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import { asRecord } from './lines.js';

const LOGIN_FIELDS = ['authMethod', 'apiProvider', 'email', 'orgId', 'subscriptionType', 'planTier'];
const CREDENTIAL_VARIABLES = ['CLAUDE_CODE_OAUTH_TOKEN', 'ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN'];

export class ClaudeCodeSignedOutError extends Error {
  constructor() {
    super('Claude Code is not signed in. Run `claude`, sign in, then run `/reload` in Felan.');
  }
}

/**
 * Identifies the login Claude Code would use, without exposing its credentials. A signed-out Claude Code still lists
 * its base models, so the model list cannot tell. Returns undefined when Claude Code does not report its login.
 */
export async function claudeCodeLogin(path: string, env: NodeJS.ProcessEnv): Promise<string | undefined> {
  // A signed-out Claude Code reports its status and exits with code 1.
  const stdout = await new Promise<string>(resolve => {
    execFile(path, ['auth', 'status'], { cwd: tmpdir(), env, timeout: 5_000, killSignal: 'SIGKILL', maxBuffer: 64 * 1024 },
      (_error, output) => resolve(output));
  });
  let status: Record<string, unknown> | undefined;
  try { status = asRecord(JSON.parse(stdout)); } catch { return undefined; }
  if (typeof status?.loggedIn !== 'boolean') return undefined;
  if (!status.loggedIn) throw new ClaudeCodeSignedOutError();
  return createHash('sha256').update(JSON.stringify([
    LOGIN_FIELDS.map(field => status[field] ?? null), CREDENTIAL_VARIABLES.map(name => env[name] ?? null),
  ])).digest('hex');
}
