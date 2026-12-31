import { Type, type Static } from 'typebox';
import { CounterSchema, text } from './schema.js';

export const PublishedGitSchema = Type.Object({
  repository: Type.Boolean(), branch: Type.Optional(text(1024, 1)), worktree: Type.Optional(Type.Boolean()),
  ahead: Type.Optional(CounterSchema), behind: Type.Optional(CounterSchema), changes: Type.Optional(CounterSchema),
});
export type PublishedGit = Static<typeof PublishedGitSchema>;
