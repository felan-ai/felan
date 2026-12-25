import { methods, type AgentContext, type ElicitationSchema, type ElicitationPropertySchema, type RequestPermissionResponse } from '@agentclientprotocol/sdk/unstable';
import { validateInteractionAnswer, type Interaction, type InteractionAnswer, type UiInput, type UiValues } from '@felan-ai/session-protocol';
import type { SessionClient } from '../client/client.js';
import { presentUiForm, uiText, type UiFormDriver } from '../client/ui.js';
import { elicitAskUser } from './ask-user.js';
import { accepted } from './daemon-session.js';
import type { AcpProtocolUpdates } from './protocol-updates.js';
import { createAcpToolCallUpdate } from './session-updates.js';

/** @internal */
export function genericElicitationSchema(input: UiInput): ElicitationSchema {
  const properties: Record<string, ElicitationPropertySchema> = Object.create(null);
  for (const field of input.fields) {
    const common = { title: uiText(field.label), ...(input.defaults && Object.hasOwn(input.defaults, field.id) ? { default: input.defaults[field.id] } : {}) };
    switch (field.kind) {
      case 'string': properties[field.id] = { ...common, type: 'string', maxLength: field.maxLength, ...(field.placeholder ? { description: uiText(field.placeholder) } : {}) }; break;
      case 'number': properties[field.id] = { ...common, type: 'number', ...(field.minimum === undefined ? {} : { minimum: field.minimum }), ...(field.maximum === undefined ? {} : { maximum: field.maximum }) }; break;
      case 'boolean': properties[field.id] = { ...common, type: 'boolean' }; break;
      case 'enum': properties[field.id] = { ...common, type: 'string', oneOf: field.options.map(option => ({ const: option.id, title: uiText(option.label) })) }; break;
      case 'multi_select': properties[field.id] = { ...common, type: 'array', items: { type: 'string', enum: field.options.map(option => option.id) }, maxItems: field.maxSelections, uniqueItems: true }; break;
    }
  }
  return { type: 'object', properties, required: input.fields.filter(field => field.required).map(field => field.id) };
}

export class AcpProtocolInteractions {
  readonly #pending = new Map<string, AbortController>();
  readonly #attempted = new Map<string, boolean>();
  readonly #submitting = new Set<AbortController>();
  readonly #failed = new Set<string>();
  readonly #subagentAnswers = new Set<Promise<void>>();
  #closed = false;
  #detached = 0;

  constructor(
    readonly daemon: SessionClient,
    readonly session: string,
    readonly client: AgentContext,
    readonly updates: AcpProtocolUpdates,
    readonly supportsForms: boolean,
    readonly report: (error: unknown) => void,
    readonly handlesHostInteractions: () => boolean = () => true,
    readonly handlesSubagent: (session: string) => boolean = () => false,
    readonly autoApproves: () => boolean = () => false,
    readonly beforeUserRequest?: () => Promise<void>,
  ) {}

  get waitingForUser(): boolean {
    return [...this.#pending].some(([id, controller]) => this.#attempted.get(id) === false && !this.#submitting.has(controller));
  }

  /** Resolves once no subagent request is open in the client. */
  async subagentsAnswered(signal: AbortSignal): Promise<void> {
    while (this.#subagentAnswers.size && !signal.aborted) await this.race(Promise.race(this.#subagentAnswers), signal);
  }

  /** Asks again for requests the client failed to handle. Some clients reject requests that arrive between prompts. */
  retryFailed(): void {
    for (const id of this.#failed) this.#attempted.delete(id);
    this.#failed.clear();
    this.reconcile();
  }

  reconcile(): void {
    if (this.#closed) return;
    const attachment = this.daemon.getAttachment(this.session);
    if (this.daemon.status !== 'ready' || attachment?.state.status !== 'live') {
      for (const [id, controller] of this.#pending) {
        if (!this.#submitting.has(controller)) { controller.abort(); this.#pending.delete(id); }
      }
      for (const id of this.#attempted.keys()) if (!this.#pending.has(id)) this.#attempted.delete(id);
      return;
    }
    const capabilities = this.daemon.capabilities;
    const interactions = this.daemon.getInteractions({ includeSessions: true }).filter(item =>
      (item.scope.kind === 'host' ? this.handlesHostInteractions() : item.scope.session === this.session || this.handlesSubagent(item.scope.session))
      && capabilities?.interactionKinds.includes(item.request.kind));
    const waiting = new Set(interactions.map(item => item.id));
    for (const [id, controller] of this.#pending) if (!waiting.has(id) && !this.#submitting.has(controller)) { controller.abort(); this.#pending.delete(id); }
    for (const id of this.#attempted.keys()) if (!waiting.has(id)) this.#attempted.delete(id);
    for (const id of this.#failed) if (!waiting.has(id)) this.#failed.delete(id);
    for (const interaction of interactions) {
      const request = interaction.request;
      const allow = this.autoApproves() && interaction.scope.kind === 'session' && request.kind === 'tool_approval'
        ? request.options.find(option => isAllow(option.id)) : undefined;
      if (allow && this.#attempted.get(interaction.id) === false) {
        const previous = this.#pending.get(interaction.id);
        if (previous && this.#submitting.has(previous)) continue;
        previous?.abort();
        this.#pending.delete(interaction.id);
        this.#attempted.delete(interaction.id);
      }
      if (this.#attempted.has(interaction.id) || this.#pending.has(interaction.id) || this.#pending.size >= 32 || this.#detached >= 128) continue;
      this.#attempted.set(interaction.id, allow !== undefined);
      const controller = new AbortController();
      this.#pending.set(interaction.id, controller);
      const answered: Promise<void> = this.answer(interaction, controller, allow?.id).catch(error => {
        if (controller.signal.aborted) return;
        this.#failed.add(interaction.id);
        this.report(error);
      }).finally(() => {
        this.#subagentAnswers.delete(answered);
        if (this.#pending.get(interaction.id) === controller) this.#pending.delete(interaction.id);
        this.reconcile();
      });
      if (this.isSubagent(interaction)) this.#subagentAnswers.add(answered);
    }
  }

  close(): void {
    this.#closed = true;
    for (const controller of this.#pending.values()) controller.abort();
    this.#pending.clear(); this.#attempted.clear();
  }

  private async answer(interaction: Interaction, controller: AbortController, allowedOption?: string): Promise<void> {
    const signal = controller.signal;
    const request = interaction.request;
    const prefix = this.isSubagent(interaction) ? 'Subagent: ' : '';
    let call: Awaited<ReturnType<AcpProtocolUpdates['pendingCall']>>;
    if (allowedOption === undefined) {
      if (request.kind === 'tool_approval') {
        if (!prefix) call = await this.updates.pendingCall(request.toolCallId, signal);
        call ??= this.summarizedCall(request, prefix);
      }
      await (this.beforeUserRequest?.() ?? this.updates.flush());
    }
    if (signal.aborted) return;
    let answer: InteractionAnswer | { cancelled: true; reason: 'user' } | undefined;
    if (allowedOption !== undefined) answer = { kind: 'tool_approval', optionId: allowedOption };
    else if (request.kind === 'tool_approval') {
      const response = await this.race(this.client.request<RequestPermissionResponse>(methods.client.session.requestPermission, {
        sessionId: this.session,
        toolCall: { ...call ?? { toolCallId: this.updates.toolId(request.toolCallId), title: `${prefix}${request.toolName}`, kind: 'other' }, status: 'pending',
          content: [{ type: 'content', content: { type: 'text', text: request.summary } }] },
        options: request.options.map(option => ({ optionId: option.id, name: option.title,
          kind: isAllow(option.id) ? 'allow_once' as const : 'reject_once' as const })),
      }, { cancellationSignal: signal }), signal);
      if (response?.outcome.outcome === 'selected') answer = { kind: 'tool_approval', optionId: response.outcome.optionId };
      else if (response?.outcome.outcome === 'cancelled') answer = { cancelled: true, reason: 'user' };
    } else if (this.supportsForms) {
      const elicit = (message: string, schema: ElicitationSchema) => this.elicit(`${prefix}${message}`, schema, signal);
      if (request.kind === 'form') {
        const asked = await elicitAskUser(request.form, elicit);
        const result = asked === undefined ? await presentUiForm(request.form, this.formDriver(prefix), signal) : asked;
        if (result) answer = result;
        else if (!signal.aborted) answer = { cancelled: true, reason: 'user' };
      } else if (request.kind === 'select') {
        const schema: ElicitationSchema = { type: 'object', properties: { value: request.multiple
          ? { type: 'array', items: { type: 'string', enum: request.choices.map(choice => choice.id) } }
          : { type: 'string', enum: request.choices.map(choice => choice.id) } }, required: ['value'] };
        const result = await elicit(request.title, schema);
        if (result === null) answer = { cancelled: true, reason: 'user' };
        else if (result) answer = { kind: 'select', choices: Array.isArray(result.value) ? result.value as string[] : [result.value as string] };
      } else if (request.kind === 'confirm' || request.kind === 'dependency') {
        const title = request.kind === 'confirm' ? request.title : request.dependency;
        const result = await elicit(`${title}\n\n${request.message}`, { type: 'object', properties: { value: { type: 'boolean' } }, required: ['value'] });
        if (result === null) answer = { cancelled: true, reason: 'user' };
        else if (result) answer = request.kind === 'confirm' ? { kind: 'confirm', confirmed: result.value as boolean }
          : { kind: 'dependency', approved: result.value as boolean };
      } else if (request.kind === 'input' || request.kind === 'editor') {
        const result = await elicit(request.title, { type: 'object', properties: { value: { type: 'string', maxLength: 32 * 1024,
          ...(request.initialValue === undefined ? {} : { default: request.initialValue }),
          ...(request.kind === 'input' && request.placeholder ? { description: request.placeholder } : {}) } }, required: ['value'] });
        if (result === null) answer = { cancelled: true, reason: 'user' };
        else if (result) answer = { kind: request.kind, text: result.value as string };
      }
    }
    if (signal.aborted || this.#closed || !answer) return;
    if (this.daemon.status !== 'ready' || !this.daemon.getInteractions({ includeSessions: true }).some(current => current.id === interaction.id
      && JSON.stringify(current.request) === JSON.stringify(interaction.request)
      && JSON.stringify(current.scope) === JSON.stringify(interaction.scope) && current.authority === interaction.authority)) return;
    if (!('cancelled' in answer)) validateInteractionAnswer(interaction, answer);
    this.#submitting.add(controller);
    try { accepted(await this.daemon.request('interaction.answer', { interactionId: interaction.id, answer },
      interaction.scope.kind === 'session' ? { session: interaction.scope.session } : undefined)); }
    finally { this.#submitting.delete(controller); }
  }

  private isSubagent({ scope }: Interaction): boolean { return scope.kind === 'session' && scope.session !== this.session; }

  /** The call as the daemon summarized it. Clients can show the command or path only from structured input. */
  private summarizedCall({ toolCallId, toolName, summary }: Extract<Interaction['request'], { kind: 'tool_approval' }>, prefix: string) {
    let input: unknown;
    try { input = JSON.parse(summary.slice(summary.indexOf('\n') + 1)); }
    catch { return undefined; }
    const call = createAcpToolCallUpdate(this.updates.cwd, this.updates.toolId(toolCallId), toolName, input);
    return { ...call, title: `${prefix}${call.title}`, name: toolName };
  }

  private formDriver(prefix: string): UiFormDriver {
    return {
      choose: async (message, options, signal) => {
        const result = await this.elicit(`${prefix}${message}`, { type: 'object', properties: {
          choice: { type: 'string', oneOf: options.map(option => ({ const: option.id, title: option.label })) },
        }, required: ['choice'] }, signal);
        if (!result) return undefined;
        if (typeof result.choice !== 'string' || !options.some(option => option.id === result.choice)) throw new Error('Invalid generic UI choice.');
        return result.choice;
      },
      fields: async (message, input, signal) => {
        if (!input.fields.length) return {};
        const result = await this.elicit(`${prefix}${message}`, genericElicitationSchema(input), signal);
        return result ? result as UiValues : undefined;
      },
    };
  }

  private async elicit(message: string, requestedSchema: ElicitationSchema, signal: AbortSignal): Promise<Record<string, unknown> | null | undefined> {
    const response = await this.race(this.client.request(methods.client.elicitation.create,
      { mode: 'form', sessionId: this.session, message, requestedSchema }, { cancellationSignal: signal }), signal);
    if (!response) return undefined;
    if (response.action !== 'accept') return null;
    return response.content as Record<string, unknown>;
  }

  private async race<T>(request: Promise<T>, signal: AbortSignal): Promise<T | undefined> {
    this.#detached++;
    void request.then(() => { this.#detached--; }, () => { this.#detached--; });
    let abort = () => {};
    try {
      return await Promise.race([request, new Promise<undefined>(resolve => {
        abort = () => resolve(undefined);
        if (signal.aborted) abort(); else signal.addEventListener('abort', abort, { once: true });
      })]);
    } finally { signal.removeEventListener('abort', abort); }
  }
}

function isAllow(id: string): boolean { return /^(allow|approve)/u.test(id); }
