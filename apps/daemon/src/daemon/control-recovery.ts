import type { Interaction } from '@felan-ai/session-protocol';
import type { ControlState } from './control-state.js';
import type { ContinueRecord } from './run-hold.js';

export interface RecoveryPlan {
  resumableContinuations: string[];
  reconcileDetached: string[];
  missingResources: string[];
  /** Open root sessions with a background job that may still run or still owes a finish notice. */
  restoreSessions: string[];
  /** Runs a previous daemon held at a step end, parents before children; the registry continues them. */
  continueRuns: ContinueRecord[];
  changedSessions: Set<string>;
  changedInteractions: Map<string, string>;
}

export function recoverControlState(state: ControlState, now: number, held: readonly ContinueRecord[] = []): RecoveryPlan {
  const plan: RecoveryPlan = { resumableContinuations: [], reconcileDetached: [], missingResources: [], restoreSessions: [], continueRuns: [], changedSessions: new Set(), changedInteractions: new Map() };
  const sessions = new Map(state.sessions.map(session => [session.id, session]));
  const continuing = new Set<string>();
  for (const record of held) {
    const session = sessions.get(record.session);
    if (!session || session.state !== 'open' || session.deletedAt !== undefined || session.root !== record.root
      || session.run.id !== record.run.id || !['running', 'waiting'].includes(session.run.state)
      || session.execution && (session.execution.completedAt || !session.execution.startedAt)) continue;
    continuing.add(session.id); plan.continueRuns.push(record);
  }
  const depths = new Map<string, number>();
  const depth = (id: string): number => {
    const path: string[] = []; let row = sessions.get(id);
    while (row?.parent && !depths.has(row.id)) { path.push(row.id); row = sessions.get(row.parent); }
    let count = row ? depths.get(row.id) ?? 0 : -1;
    for (const id of path.reverse()) depths.set(id, ++count);
    return depths.get(id) ?? 0;
  };
  plan.continueRuns.sort((a, b) => depth(a.session) - depth(b.session));
  const owed = new Set(state.resources.filter(resource => resource.kind === 'detached'
    && (resource.state === 'running' || resource.state === 'reconciling' || resource.notice === 'pending')).map(resource => resource.session));
  // A child's notice would start a turn nobody waits for, so only roots are restored.
  plan.restoreSessions = state.sessions.filter(session => owed.has(session.id) && session.state === 'open'
    && session.deletedAt === undefined && session.parent === undefined).map(session => session.id);
  state.requests = state.requests.map(request => {
    if (request.phase === 'terminal') return request;
    const dispatched = request.phase === 'dispatch_intent';
    return { ...request, phase: 'terminal', response: { v: 1, re: request.id, outcome: dispatched ? 'indeterminate' : 'rejected', error: {
      code: dispatched ? 'indeterminate' : 'unavailable', retryable: false,
      message: dispatched ? 'Dispatch may have occurred before interruption; do not automatically retry.' : 'Request was not dispatched before interruption; a new explicit request is required.',
    } } };
  });
  state.sessions = state.sessions.map(session => {
    if (continuing.has(session.id)) {
      if (session.residency === 'evicted' && session.run.state === 'running') return session;
      plan.changedSessions.add(session.id);
      return { ...session, residency: 'evicted', run: { ...session.run, state: 'running' } };
    }
    if (session.execution && !session.execution.completedAt) {
      const { message: _message, ...execution } = session.execution;
      session = { ...session, execution: { ...execution, completedAt: new Date(now).toISOString(), outcome: 'cancelled',
        error: { code: 'host_shutdown', message: 'Execution was interrupted by daemon restart.' },
        completionPending: execution.request.notifyOnCompletion === true } };
      plan.changedSessions.add(session.id);
    }
    if (session.residency !== 'evicted' || !['idle', 'interrupted'].includes(session.run.state)) {
      session = { ...session, residency: 'evicted', run: session.run.state === 'idle' ? session.run : { ...session.run, state: 'interrupted' } };
      plan.changedSessions.add(session.id);
    }
    return session;
  });
  state.resources = state.resources.map(resource => {
    if (resource.state !== 'running' && resource.state !== 'reconciling') return resource;
    plan.changedSessions.add(resource.session);
    (resource.kind === 'detached' ? plan.reconcileDetached : plan.missingResources).push(resource.id);
    return { ...resource, state: resource.kind === 'detached' ? 'reconciling' : 'missing', updatedAt: now };
  });
  state.interactions = state.interactions.map((interaction): Interaction => {
    if (interaction.state !== 'waiting' && interaction.state !== 'deferred') return interaction;
    const expired = interaction.expiresAt !== undefined && interaction.expiresAt <= now;
    if (!expired && interaction.state === 'deferred' && interaction.deferrable) return interaction;
    if (interaction.scope.kind === 'session') {
      plan.changedSessions.add(interaction.scope.session);
      plan.changedInteractions.set(interaction.id, interaction.scope.session);
    }
    if (expired) return { ...interaction, state: 'expired', resolvedAt: now, result: { cancelled: true, reason: 'timeout' } };
    if (interaction.deferrable) return { ...interaction, state: 'deferred', expiresAt: interaction.expiresAt ?? now + 30 * 60 * 1000 };
    return { ...interaction, state: 'cancelled', resolvedAt: now, result: { cancelled: true, reason: 'restart' } };
  });
  const interactions = new Map(state.interactions.map(interaction => [interaction.id, interaction]));
  state.continuations = state.continuations.map(continuation => {
    if (continuation.phase === 'dispatch_intent') {
      plan.changedSessions.add(continuation.session);
      return { ...continuation, phase: 'indeterminate', updatedAt: now };
    } else if (continuation.phase === 'ready') {
      const interaction = interactions.get(continuation.interaction);
      const session = sessions.get(continuation.session);
      if (interaction?.state === 'answered' && interaction.deferrable && session?.state === 'open') plan.resumableContinuations.push(continuation.id);
      else { plan.changedSessions.add(continuation.session); return { ...continuation, phase: 'cancelled', updatedAt: now }; }
    }
    return continuation;
  });
  return plan;
}
