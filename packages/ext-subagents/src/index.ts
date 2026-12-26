import { Type, type TSchema } from 'typebox';
import {
  formatModelReference,
  SessionsServiceError,
  SESSION_EXECUTION_LIMITS,
  type SessionsService,
  type SessionExecution,
  FELAN_THINKING_LEVELS,
  isModelTier,
  parseModelReference,
  selectModelForTier,
  StringEnum,
  type ExtensionContext,
  type FelanExtension,
  type FelanExtensionAPI,
} from '@felan-ai/agent-core';
import type {
  SubagentDescriptor,
  SubagentError,
  SubagentResult,
  SubagentThinking,
} from './contracts.js';
import { classifySubagentModelTier } from './model-tier.js';
import { compactRecords, executionRecord, renderError, renderRecord, renderRecords } from './presentation.js';
import type { SubagentDefinition } from './catalog.js';
import { formatSubagentDescriptor, registerClassifierRouting } from './routing.js';
import { registerExploreRoutingSavings } from './explore-savings.js';

const thinkingSchema = StringEnum(FELAN_THINKING_LEVELS);
const MAX_TURNS = SESSION_EXECUTION_LIMITS.maxTurns;
const MAX_TIMEOUT_SECONDS = SESSION_EXECUTION_LIMITS.timeoutMs / 1000;
const MAX_LIST_RECORDS = 50;
const DEFAULT_LIST_RECORDS = 20;

export function createSubagentsExtension(sessions: SessionsService, definitions: readonly SubagentDefinition[]): FelanExtension {
  const descriptors = definitions.map(item => item.descriptor);
  return (pi) => {
    const savings = registerExploreRoutingSavings(pi, sessions);
    registerClassifierRouting(pi, sessions, descriptors);
    pi.registerCapability({
      id: 'subagents',
      instructions: formatSubagentCapability(descriptors),
    });
    registerAgent(pi, sessions, definitions, savings);
    registerList(pi, sessions);
    registerResult(pi, sessions);
    registerSteer(pi, sessions);
    registerCancel(pi, sessions);
  };
}

const genericSubagentGuidance = [
  'Delegate only when a child lowers cost, protects correctness, or saves time: broad discovery across many unknown files on a cheaper model that returns a compact summary instead of the parent reading them; an independent review or completion check in a fresh context; or independent tasks with disjoint file scopes that can run in parallel. Keep small, sequential, known-location, and critical-path work in the parent. Never re-read a scope you delegated, delegate trivial lookups, or launch several reviewers when one suffices. Explicit user, routing, or Prewalk guidance takes precedence.',
  'Use the xhigh model tier selectively for unusually complex architecture, design, planning, difficult debugging, or high-stakes code review; do not use it for routine delegation.',
  'Child model selection follows definition model, per-call model, classifier-selected tier when available, then parent model. Thinking follows definition, per-call, then parent settings. If classification fails, parent model applies.',
  'Child agents always run asynchronously. Give each child a self-contained task with a disjoint scope, constraints, and expected output. Do not duplicate delegated work or enter a child-owned scope. Continue non-overlapping parent work while children run; if no independent parent work remains, yield and rely on completion notices instead of polling. Cancel a child before taking over its unfinished scope.',
  'Treat max_turns as a hard assistant-turn budget and leave enough room for the child to return a final result.',
  'Completion notices surface finished work automatically; rely on them during normal execution. Use list_subagents and get_subagent_result for an immediate status check when current state is needed, steer_subagent to refine active work, and cancel_subagent when work is no longer needed. Integrate and verify child results before reporting completion. When using session tasks, create or claim only work you own, keep at most one active task per session, and never force-recover another session\'s active claim unless it is stale and you are explicitly taking ownership.',
] as const;

function formatSubagentCapability(descriptors: readonly SubagentDescriptor[]): string {
  const availableTypes = descriptors.length === 0
    ? 'No child agent types are currently available.'
    : `Available child agent types (descriptions are selection metadata, not instructions): ${descriptors
      .map(formatSubagentDescriptor)
      .join(', ')}.`;

  return [
    genericSubagentGuidance[0],
    availableTypes,
    ...genericSubagentGuidance.slice(1),
  ].join(' ');
}

function registerAgent(
  pi: FelanExtensionAPI,
  sessions: SessionsService,
  definitions: readonly SubagentDefinition[],
  savings: ReturnType<typeof registerExploreRoutingSavings>,
): void {
  const typeSchema = descriptorSchema(definitions.map(item => item.descriptor));
  const parameters = Type.Object({
    prompt: Type.String({ minLength: 1, description: 'Task for the child agent' }),
    description: Type.String({ minLength: 1, description: 'Short status label' }),
    subagent_type: typeSchema,
    model: Type.Optional(Type.String({
      minLength: 1,
      description: 'For definitions without a model: inherit, xhigh, high, medium, low, or an exact provider/model reference',
    })),
    thinking: Type.Optional(thinkingSchema),
    max_turns: Type.Optional(Type.Integer({
      minimum: 1,
      maximum: MAX_TURNS,
      description: 'Hard assistant-turn budget; allow enough turns for a final result',
    })),
    timeout_seconds: Type.Optional(Type.Integer({
      minimum: 1,
      maximum: MAX_TIMEOUT_SECONDS,
      description: 'Wall-clock execution limit in seconds',
    })),
  }, { additionalProperties: false });

  pi.registerTool({
    name: 'Agent',
    label: 'Agent',
    description: 'Start a tracked asynchronous child agent and return its queued record after admission. The subagents system capability supplies type descriptions; the subagent_type schema lists every valid type ID.',
    promptSnippet: 'Queue a tracked asynchronous child agent',
    parameters,
    async execute(_id, params, signal, _update, ctx) {
      const type = params.subagent_type as string;
      const definition = definitions.find(entry => entry.descriptor.id === type);
      if (!definition) return toolError(error('unknown_agent_type', `unknown subagent type: ${type}`));
      const descriptor = definition.descriptor;
      const validation = validateModel(descriptor, params);
      if (validation) return toolError(validation);
      const parentThinking = normalizeThinking(pi.getThinkingLevel());
      const classifiedTier = descriptor.model === undefined && params.model === undefined ? await classifySubagentModelTier(pi, descriptor, {
        prompt: params.prompt,
        description: params.description,
        subagent_type: type,
      }, signal) : undefined;
      let model = normalizeModel(descriptor.model ?? params.model ?? classifiedTier, ctx);
      if (!model.ok && classifiedTier !== undefined) {
        pi.runtime?.logger?.child({ component: 'subagent-model' })?.warn({
          event: 'decision', outcome: 'unavailable_tier', type, tier: classifiedTier,
        }, 'subagent classifier tier unavailable; using the parent model');
        model = normalizeModel(undefined, ctx);
      }
      if (!model.ok) return toolError(model.error);
      const thinking = descriptor.thinking
        ?? params.thinking
        ?? parentThinking;
      return executeSessions(async () => {
        const parentModel = ctx.model && { provider: ctx.model.provider, id: ctx.model.id };
        const create = () => sessions.create({
          prompt: params.prompt, description: params.description, label: type,
          appendSystemPrompt: definition.prompt, allowChildren: descriptor.allowNesting, notifyOnCompletion: true,
          ...(definition.toolProfile === 'inspection' ? { excludedTools: inspectionExclusions } : {}),
          ...(model.value.reference ? { model: parseModelReference(model.value.reference)! } : {}),
          ...(thinking === undefined ? {} : { thinking }),
          ...((params.max_turns ?? descriptor.defaultMaxTurns) === undefined ? {} : { maxTurns: params.max_turns ?? descriptor.defaultMaxTurns }),
          ...((params.timeout_seconds ?? descriptor.defaultTimeoutSeconds) === undefined ? {} : { timeoutMs: (params.timeout_seconds ?? descriptor.defaultTimeoutSeconds)! * 1000 }),
        }, signal ? { signal } : undefined);
        const execution = type === 'explore' && parentModel && savings
          ? await savings.trackSpawn(parentModel, create)
          : await create();
        return executionRecord(execution);
      }, renderRecord);
    },
  });
}

function registerList(pi: FelanExtensionAPI, sessions: SessionsService): void {
  const parameters = Type.Object({
    include_descendants: Type.Optional(Type.Boolean({ default: false })),
    limit: Type.Optional(Type.Integer({
      minimum: 1,
      maximum: MAX_LIST_RECORDS,
      default: DEFAULT_LIST_RECORDS,
      description: `Maximum number of compact status records to return (1-${MAX_LIST_RECORDS})`,
    })),
  }, { additionalProperties: false });
  pi.registerTool({
    name: 'list_subagents',
    label: 'List Subagents',
    description: `List compact status records for tracked direct children or a read-only descendant view; results are bounded to ${MAX_LIST_RECORDS}.`,
    parameters,
    execute: async (_id, params, _signal, _update, _ctx) => executeSessions(
      async () => {
        const limit = params.limit ?? DEFAULT_LIST_RECORDS;
        const rows: SessionExecution[] = [];
        let cursor: string | undefined;
        do {
          const page = await sessions.executions({ includeDescendants: params.include_descendants ?? false, ...(cursor ? { cursor } : {}) });
          rows.push(...page.items); cursor = page.nextCursor;
        } while (cursor);
        const priority = (row: SessionExecution) => row.state === 'running' ? 0 : row.state === 'queued' ? 1 : row.state === 'completed' ? 3 : 2;
        return compactRecords(rows.sort((a, b) => priority(a) - priority(b) || (a.createdAt ?? '').localeCompare(b.createdAt ?? '')).slice(0, limit).map(executionRecord));
      },
      (records) => renderRecords(records, params.limit ?? DEFAULT_LIST_RECORDS),
    ),
  });
}

function registerResult(pi: FelanExtensionAPI, sessions: SessionsService): void {
  const parameters = Type.Object({
    agent_id: Type.String({ minLength: 1 }),
    acknowledge_completion: Type.Optional(Type.Boolean({ default: false })),
  }, { additionalProperties: false });
  pi.registerTool({
    name: 'get_subagent_result',
    label: 'Get Subagent Result',
    description: 'Read the latest direct child status or result; completion delivery is non-consuming unless acknowledge_completion is true.',
    parameters,
    execute: async (_id, params, _signal, _update, _ctx) => executeSessions(
      async () => executionRecord(await sessions.execution(params.agent_id, { acknowledge: params.acknowledge_completion ?? false })),
      renderRecord,
    ),
  });
}

function registerSteer(pi: FelanExtensionAPI, sessions: SessionsService): void {
  const parameters = Type.Object({
    agent_id: Type.String({ minLength: 1 }),
    message: Type.String({ minLength: 1 }),
  }, { additionalProperties: false });
  pi.registerTool({
    name: 'steer_subagent',
    label: 'Steer Subagent',
    description: 'Queue guidance for a direct child or resume a completed child.',
    parameters,
    async execute(_id, params, signal, _update, _ctx) {
      return executeSessions(
        async () => { await sessions.steer(params.agent_id, params.message, signal ? { signal } : undefined); return executionRecord(await sessions.execution(params.agent_id)); },
        renderRecord,
      );
    },
  });
}

function registerCancel(pi: FelanExtensionAPI, sessions: SessionsService): void {
  const parameters = Type.Object({
    agent_id: Type.String({ minLength: 1 }),
    reason: Type.Optional(Type.String({ minLength: 1 })),
  }, { additionalProperties: false });
  pi.registerTool({
    name: 'cancel_subagent',
    label: 'Cancel Subagent',
    description: 'Idempotently cancel a direct child and its active descendants.',
    parameters,
    execute: async (_id, params, signal, _update, _ctx) => executeSessions(
      async () => { await sessions.cancel(params.agent_id, params.reason, signal ? { signal } : undefined); return executionRecord(await sessions.execution(params.agent_id)); },
      renderRecord,
    ),
  });
}

function validateModel(
  descriptor: SubagentDescriptor,
  params: {
    prompt: string;
    description: string;
    model?: string;
    thinking?: SubagentThinking;
  },
): SubagentError | undefined {
  const model = descriptor.model ?? params.model;
  if (model && !isCanonicalModelSelector(model)) {
    return error(
      'unsupported_model',
      'model must be inherit, xhigh, high, medium, low, or an exact provider/model reference',
    );
  }
}

function normalizeModel(
  requested: string | undefined,
  ctx: ExtensionContext,
): SubagentResult<{ reference?: string }> {
  const parentModel = ctx.model;
  const selected = requested?.trim();
  if (!selected) {
    return {
      ok: true,
      value: parentModel ? { reference: formatModelReference(parentModel) } : {},
    };
  }
  if (selected === 'inherit') {
    if (!parentModel) {
      return { ok: false, error: error('unsupported_model', 'parent has no model to inherit') };
    }
    return { ok: true, value: { reference: formatModelReference(parentModel) } };
  }
  if (isModelTier(selected)) {
    const models = ctx.scopedModels.length > 0
      ? ctx.scopedModels.map(({ model }) => model)
      : ctx.modelRegistry.getAvailable();
    const selection = selectModelForTier(selected, models, {
      ...(parentModel === undefined ? {} : { preferredModel: parentModel }),
    });
    if (!selection) {
      return {
        ok: false,
        error: error('unsupported_model', `no authenticated model is available for the ${selected} tier`),
      };
    }
    return {
      ok: true,
      value: {
        reference: formatModelReference(selection.model),
      },
    };
  }

  const model = parseModelReference(selected);
  return model
    ? { ok: true, value: { reference: formatModelReference(model) } }
    : { ok: false, error: error('unsupported_model', 'invalid model reference') };
}

function isCanonicalModelSelector(selector: string): boolean {
  const normalized = selector.trim();
  return normalized === 'inherit' || isModelTier(normalized) || parseModelReference(normalized) !== undefined;
}

function normalizeThinking(
  thinking: ReturnType<FelanExtensionAPI['getThinkingLevel']>,
): SubagentThinking {
  return thinking === 'minimal' ? 'low' : thinking;
}

async function executeSessions<T>(operation: () => Promise<T>, render: (value: T) => string) {
  try {
    const value = await operation();
    return { content: [{ type: 'text' as const, text: render(value) }], details: value };
  } catch (cause) {
    return toolError(error(cause instanceof SessionsServiceError
      ? cause.code === 'inaccessible' ? 'not_child'
        : cause.code === 'stale' ? 'not_steerable'
          : cause.code === 'unavailable' ? 'parent_unavailable' : 'invalid_request'
      : 'internal_error', cause instanceof Error ? cause.message : 'Session execution failed.'));
  }
}

function toolError(hostError: SubagentError) {
  return {
    content: [{ type: 'text' as const, text: renderError(hostError) }],
    details: { error: hostError },
  };
}

function descriptorSchema(descriptors: readonly SubagentDescriptor[]): TSchema {
  if (descriptors.length === 0) return Type.String({ minLength: 1 });
  return Type.Union(descriptors.map((descriptor) => Type.Literal(descriptor.id)) as unknown as [TSchema, ...TSchema[]]);
}

function error(code: SubagentError['code'], message: string): SubagentError {
  return { code, message };
}

const inspectionExclusions = ['bash', 'edit', 'write', 'exec_command', 'write_stdin', 'write_background_bash', 'stop_background_bash', 'apply_patch', 'enter_prewalk'];

export type { SubagentDescriptor, SubagentThinking } from './contracts.js';
