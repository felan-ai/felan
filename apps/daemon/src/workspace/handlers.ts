import type { WorkspaceEvent, WorkspaceMethod, WorkspaceParams, WorkspaceResult } from '@felan-ai/session-protocol';
import type { WorkspaceEventSink } from './browser.js';
import type { WorkspaceFolder, WorkspaceTarget } from './paths.js';

export type WorkspaceModel = (prompt: { instructions: string; input: string }) => Promise<string>;

export interface WorkspaceContext {
  readonly session: string;
  readonly caller: object;
  readonly modelAvailable: boolean;
  readonly browserSink: WorkspaceEventSink | undefined;
  lookup(): Promise<WorkspaceTarget | undefined>;
  folder(): Promise<WorkspaceFolder | undefined>;
  watch(enabled: boolean): Promise<null>;
  emit(event: WorkspaceEvent): void;
  refresh(): void;
  ask: WorkspaceModel;
}

export type WorkspaceHandler<M extends WorkspaceMethod> =
  (context: WorkspaceContext, params: WorkspaceParams<M>) => WorkspaceResult<M> | Promise<WorkspaceResult<M>>;
export type WorkspaceDispatch<M extends WorkspaceMethod = WorkspaceMethod> = { [K in M]: WorkspaceHandler<K> };
