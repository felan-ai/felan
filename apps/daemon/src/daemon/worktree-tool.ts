import { execFile } from 'node:child_process';
import { join } from 'node:path';
import { promisify } from 'node:util';
import type { InlineExtension } from '@felan-ai/agent-core';
import { Type } from 'typebox';
import { diagnosticMessage } from './admission.js';
import type { HostServices } from './host-services.js';
import type { SessionRegistry } from './registry.js';
import { pathInside } from './target.js';
import { createWorktree, describeFolder, listWorktrees, managedWorktreePath } from './worktrees.js';

const exec = promisify(execFile);
const parameters = Type.Object({
  branch: Type.String({ description: 'Branch to work on. If it already has a worktree, only move the session there.' }),
  start_from: Type.Optional(Type.String({ description: 'Git ref or commit for a new branch. Defaults to HEAD in the current folder. Ignored if the branch already exists.' })),
}, { additionalProperties: false });

export function createWorktreeTool(registry: SessionRegistry, sessionId: string, prepareRoot?: HostServices['prepareRoot']): InlineExtension {
  return { name: '@felan-ai/daemon/worktree-tool', factory: pi => {
    pi.registerTool({
      name: 'move_to_worktree',
      label: 'Move to worktree',
      description: 'Move this session to a Git worktree when the user asks to work in one or you have already run git worktree add. Creates the worktree if needed. The move happens when this step ends. Uncommitted changes stay in the current folder.',
      promptSnippet: 'Create or reuse a Git worktree and move this session there after the current step',
      parameters,
      executionMode: 'sequential',
      async execute(_id, { branch, start_from: startFrom }, signal) {
        try {
          registry.assertNewWork(); registry.assertDispatch(sessionId);
          const { cwd, parent } = registry.options.store.sessionMetadata(sessionId);
          if (parent) throw new Error('Only root sessions can move.');
          const { owner } = registry.options;
          const { agentDir } = owner.target;
          const { root, entries } = await listWorktrees(cwd);
          let start = startFrom ?? 'HEAD';
          if (root && !branch.includes('\0') && !entries.some(entry => entry.branch === branch && !entry.missing)) {
            if (await localBranchExists(cwd, branch, signal)) start = branch;
            const destination = owner.assertOwnsPath(managedWorktreePath(agentDir, root, branch));
            if (!pathInside(join(agentDir, 'worktrees'), destination)) throw new Error('Worktree destination is outside the daemon worktrees directory.');
          }
          signal?.throwIfAborted(); owner.assertCurrent();
          const { path, created } = await createWorktree({ cwd, branch, ...(startFrom === undefined ? {} : { startFrom }), agentDir });
          const details = { kind: 'session-move', path, branch, created };
          if (cwd === path) return { content: [{ type: 'text', text: `This session already runs in ${path} on branch ${branch}.` }], details };
          const { uncommitted } = await describeFolder(cwd);
          signal?.throwIfAborted();
          await registry.requestMove(sessionId, path, 'agent', prepareRoot
            ? cwd => prepareRoot({ cwd }, { signal: signal ?? new AbortController().signal }) : undefined);
          const ready = created ? `created from ${start}` : 'already existed';
          const changes = uncommitted ? ` The current folder has ${uncommitted} uncommitted ${uncommitted === 1 ? 'change' : 'changes'}. They stay there.` : '';
          return { content: [{ type: 'text', text: `Worktree ${path} on branch ${branch} is ready (${ready}). This session moves there when this step ends. Until the host confirms the move, your tools still run in ${cwd}.${changes}` }], details };
        } catch (error) {
          return { content: [{ type: 'text', text: diagnosticMessage(error) }], details: {}, isError: true };
        }
      },
    });
  } };
}

async function localBranchExists(cwd: string, branch: string, signal?: AbortSignal): Promise<boolean> {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.toUpperCase().startsWith('GIT_')));
  return exec('git', ['show-ref', '--verify', '--quiet', `refs/heads/${branch}`], { cwd, env, timeout: 10_000, signal })
    .then(() => true, () => false);
}
