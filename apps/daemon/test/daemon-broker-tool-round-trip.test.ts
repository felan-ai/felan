import { expect, it, vi } from 'vitest';
import { OrderedAdmission } from '../src/daemon/admission.js';
import { createRegistryInteractionBroker, type InteractionBroker } from '../src/daemon/broker.js';
import { createDaemonExecutionServices } from '../src/daemon/execution-services.js';
import type { SessionRuntime } from '../src/daemon/session-runtime.js';
import { offlineModel } from './fixtures/registry.js';
import { requestId, serverFixture } from './fixtures/server.js';
import { createTestSessionRuntime } from './fixtures/session-runtime.js';

it('returns allow and reject results to the right suspended provider call with colliding tool IDs', async () => {
  const toolCallId = 'shared-tool-id';
  const toolName = 'approval_probe';
  const execute = vi.fn(async (_id: string, args: { label: string }) => ({
    content: [{ type: 'text' as const, text: `Executed ${args.label}` }],
  }));
  const suspended = new Map<string, ReturnType<typeof vi.fn>>();
  const composition: SessionRuntime = {
    ...createTestSessionRuntime(),
    async bindExtensions(context) {
      return {
        importExtension: context.importExtension,
        inlineExtensions: [{ name: 'approval-probe', factory: pi => {
          pi.registerTool({ name: toolName, label: 'Approval probe', description: 'Offline approval test',
            parameters: { type: 'object', properties: { label: { type: 'string' } }, required: ['label'] }, execute });
        } }],
        wrapStreamFunction: original => (model, context, options) => {
          const reply = suspended.get(options?.sessionId ?? '');
          if (!reply) throw new Error('Provider request has no matching session.');
          const last = context.messages.at(-1);
          if (last?.role === 'toolResult') reply(last);
          return original(model, context, options);
        },
        async dispose() {},
      };
    },
  };
  let broker!: InteractionBroker;
  const f = await serverFixture({ deferActivation: true, composition,
    respond(context) {
      const last = context.messages.at(-1);
      if (last?.role === 'user') {
        const label = typeof last.content === 'string' ? last.content : last.content.find(block => block.type === 'text')?.text;
        return [{ type: 'toolCall', id: toolCallId, name: toolName, arguments: { label } }];
      }
      return [{ type: 'text', text: 'Provider resumed' }];
    },
    servicesFactory(registry) {
      broker = createRegistryInteractionBroker(registry);
      return createDaemonExecutionServices(registry, broker, composition);
    },
  });
  const runs: Promise<unknown>[] = [];
  try {
    const second = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' }, model: offlineModel });
    const admission = new OrderedAdmission(f.store);
    const start = (binding: typeof f.root, label: string) => {
      const session = binding.sessionId;
      const client = { principal: 'owner', kind: 'headless' as const, attachment: label, sessions: [session],
        interactionKinds: ['tool_approval' as const] };
      const reply = vi.fn();
      suspended.set(session, reply);
      f.registry.tightenPolicy(session);
      broker.connected(client);
      const run = binding.runtime.session.prompt(label);
      void run.catch(() => {});
      runs.push(run);
      return { session, client, reply, run };
    };
    const allow = start(f.root, 'allowed');
    const reject = start(second, 'rejected');
    await vi.waitFor(() => expect(broker.pending()).toHaveLength(2));
    const approvalId = (session: string) => {
      const item = broker.pending().find(item => item.scope.kind === 'session' && item.scope.session === session);
      expect(item?.request).toMatchObject({ kind: 'tool_approval', toolCallId, toolName });
      return item!.id;
    };
    const allowedId = approvalId(allow.session);
    const rejectedId = approvalId(reject.session);
    const answer = (session: string, interactionId: string, optionId: string, client: typeof allow.client, id = requestId()) =>
      admission.submit({ v: 1, id, op: 'interaction.answer', session,
        params: { interactionId, answer: { kind: 'tool_approval', optionId } } }, client.principal,
      command => broker.dispatch(command, client));

    expect(execute).not.toHaveBeenCalled();
    expect(await answer(reject.session, rejectedId, 'allow-once', allow.client))
      .toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
    expect(await answer(reject.session, rejectedId, 'reject-once', reject.client)).toMatchObject({ outcome: 'accepted' });
    await reject.run;
    expect(reject.reply).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ toolCallId, toolName, isError: true,
      content: [{ type: 'text', text: 'Tool execution was not approved.' }] }));
    expect(allow.reply).not.toHaveBeenCalled();
    expect(execute).not.toHaveBeenCalled();

    const id = requestId();
    const approve = () => answer(allow.session, allowedId, 'allow-once', allow.client, id);
    const [accepted, replay] = await Promise.all([approve(), approve()]);
    expect(accepted).toMatchObject({ outcome: 'accepted' });
    expect(replay).toEqual(accepted);
    expect(await answer(allow.session, allowedId, 'allow-once', allow.client))
      .toMatchObject({ outcome: 'rejected', error: { code: 'already_resolved' } });
    await allow.run;
    expect(execute).toHaveBeenCalledOnce();
    expect(execute.mock.calls[0]?.slice(0, 2)).toEqual([toolCallId, { label: 'allowed' }]);
    expect(allow.reply).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ toolCallId, toolName, isError: false,
      content: [{ type: 'text', text: 'Executed allowed' }] }));
    expect(reject.reply).toHaveBeenCalledOnce();
    expect(broker.pending()).toEqual([]);
  } finally {
    await broker.drain();
    await Promise.allSettled(runs);
    await f.dispose();
  }
});
