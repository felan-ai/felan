import { contentText, type AgentSession } from '@felan-ai/agent-core';

export type QueuedMessage = Parameters<AgentSession['agent']['steer']>[0];
export type QueuedUserMessage = Extract<QueuedMessage, { role: 'user' }>;

export function prepareNativeQueueEdit(session: AgentSession, kind: 'steer' | 'follow_up', edits: ReadonlyMap<QueuedUserMessage, QueuedUserMessage | undefined>) {
  // Pi's public peek only shows the next delivery batch. Clearing and replaying would lose native message identity and could requeue a message Pi already drained.
  const agent = session.agent as unknown as Partial<Record<'steeringQueue' | 'followUpQueue', { messages: QueuedMessage[] }>>;
  const internals = session as unknown as {
    _steeringMessages?: string[]; _followUpMessages?: string[];
    _queuedMessagesWithImages?: WeakSet<QueuedUserMessage>; _emitQueueUpdate?(): void;
  };
  const pending = (kind === 'steer' ? agent.steeringQueue : agent.followUpQueue)?.messages;
  const texts = kind === 'steer' ? internals._steeringMessages : internals._followUpMessages;
  const { _queuedMessagesWithImages: images, _emitQueueUpdate: emit } = internals;
  if (!Array.isArray(pending) || !Array.isArray(texts) || !(images instanceof WeakSet) || typeof emit !== 'function') {
    throw Object.assign(new Error('Native queue editing is unavailable.'), { code: 'unavailable' });
  }
  for (const message of edits.keys()) if (!pending.includes(message)) {
    throw Object.assign(new Error('Queued input is no longer pending.'), { code: 'not_found' });
  }
  const userTexts = (messages: QueuedMessage[]) => messages.flatMap(message => message.role === 'user' ? [contentText(message.content, '')] : []);
  if (texts.length) {
    const observed = userTexts(pending);
    if (texts.length !== observed.length || texts.some((text, index) => text !== observed[index])) {
      throw Object.assign(new Error('Native queue editing is unavailable while delivery is in progress.'), { code: 'unavailable' });
    }
  }
  const next = pending.flatMap(message => {
    const replacement = message.role === 'user' && edits.has(message) ? edits.get(message) : message;
    return replacement ? [replacement] : [];
  });
  const nextTexts = texts.length ? userTexts(next) : [];
  return { texts: nextTexts, apply() {
    for (const [previous, replacement] of edits) {
      images.delete(previous);
      if (replacement && Array.isArray(replacement.content) && replacement.content.some(part => part.type === 'image')) images.add(replacement);
    }
    pending.splice(0, pending.length, ...next);
    texts.splice(0, texts.length, ...nextTexts);
    emit.call(session);
  } };
}
