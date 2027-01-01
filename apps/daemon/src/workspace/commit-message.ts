import { LIMITS } from '@felan-ai/session-protocol';
import { workspaceError } from './errors.js';
import { gitOutput } from './git-process.js';
import type { WorkspaceFolder } from './paths.js';

export type AskCommitMessage = (prompt: { instructions: string; input: string }) => Promise<string>;

const FILE_BYTES = 12_000;
const PATCH_BYTES = 150_000;
const INSTRUCTIONS = `You write Git commit messages. The user sends the staged changes of one commit and the subjects of recent commits in the same repository.

Reply with the commit message and nothing else: no code fence, no quotes, no explanation.
- Start with a subject line of at most 72 characters in the imperative mood, with no trailing period.
- Follow the convention of the recent subjects, such as a "feat:" or "fix:" prefix, when they share one.
- Add a body after a blank line only when the change needs one. Say what changed and why in a few short lines.
- Describe only what the diff shows.`;

function clip(value: string, bytes: number, alreadyTruncated = false): string {
  const buffer = Buffer.from(value);
  if (!alreadyTruncated && buffer.byteLength <= bytes) return value;
  const kept = buffer.subarray(0, bytes).toString('utf8');
  return `${kept.slice(0, Math.max(0, kept.lastIndexOf('\n')))}\n[diff cut here]`;
}

export async function writeCommitMessage(repository: WorkspaceFolder, ask: AskCommitMessage): Promise<string> {
  const diff = ['diff', '--cached', '--no-ext-diff', '--no-textconv', '--no-color', '--find-renames'];
  const text = async (args: string[], maxOutputBytes: number) => {
    const result = await gitOutput(repository, args, { maxOutputBytes, allowPartial: true });
    return clip(result.stdout, maxOutputBytes, result.truncated).trim();
  };
  const summary = await text([...diff, '--stat=120', '--'], 32_000);
  if (!summary) throw workspaceError('invalid_request', 'There are no staged changes to describe.');
  const [patch, subjects] = await Promise.all([
    text([...diff, '--unified=3', '--'], PATCH_BYTES),
    text(['log', '--max-count=10', '--format=%s', '--'], 8_000).catch(() => ''),
  ]);
  const files = patch.split(/^(?=diff --git )/mu).map(file => clip(file, FILE_BYTES)).join('\n');
  const reply = await ask({ instructions: INSTRUCTIONS, input: [
    ...(subjects ? [`Recent commit subjects:\n${subjects}`] : []),
    `Staged changes:\n${summary}`,
    clip(files, PATCH_BYTES),
  ].join('\n\n') });
  const fenced = /^```[^\n]*\n([\s\S]*?)\n```\s*$/u.exec(reply.trim());
  const message = (fenced?.[1] ?? reply).trim();
  const quoted = /^(["'`])([^\n]*)\1$/u.exec(message);
  const cleaned = (quoted?.[2] ?? message).trim();
  if (!cleaned) throw workspaceError('unavailable', 'The model did not return a commit message.');
  if (Buffer.byteLength(cleaned) > LIMITS.instructionsBytes) throw workspaceError('request_capacity', 'The model returned a commit message that is too long.');
  return cleaned;
}
