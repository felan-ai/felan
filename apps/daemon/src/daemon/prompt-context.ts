import type { Prompt, PromptContext } from '@felan-ai/session-protocol';

/**
 * Pi keeps a user message as text, so a prompt's context is saved as a tagged block after that text. The model reads the
 * block there, and every reader of the session file takes it out again.
 */
const OPEN = '<client_context from="';
const CLOSE = '\n</client_context>';
const SOURCE = /^[a-z][a-z0-9_-]{0,63}$/u;

/** A tag inside the context would end the block early or start a second one. */
function inert(text: string): string {
  return text.replaceAll('<client_context', '<client-context').replaceAll('</client_context>', '</client-context>');
}

export function withPromptContext(text: string, context: PromptContext | undefined): string {
  return context ? `${text}\n\n${OPEN}${context.from}">\n${inert(context.text)}${CLOSE}` : text;
}

/** Pi may add notes after the block, so text on both sides of it stays the message's own text. */
export function splitPromptContext(text: string): { text: string; context?: PromptContext } {
  const open = text.lastIndexOf(OPEN);
  if (open === -1 || open > 0 && !text.startsWith('\n\n', open - 2)) return { text };
  const start = text.indexOf('">\n', open);
  const from = start === -1 ? '' : text.slice(open + OPEN.length, start);
  const close = text.indexOf(CLOSE, start);
  if (!SOURCE.test(from) || close === -1 || close <= start + 3) return { text };
  return { text: text.slice(0, Math.max(0, open - 2)) + text.slice(close + CLOSE.length), context: { from, text: text.slice(start + 3, close) } };
}

/** Moves a context block out of the text of a prompt read back from Pi's queue. */
export function splitQueuedPrompt(prompt: Prompt): Prompt {
  const body = splitPromptContext(prompt.text);
  if (body.context) return { ...prompt, ...body };
  for (const [index, part] of (prompt.attachments ?? []).entries()) {
    if (part.type !== 'text') continue;
    const split = splitPromptContext(part.text);
    if (split.context) return { ...prompt, attachments: prompt.attachments!.map((other, at) => at === index ? { ...part, text: split.text } : other), context: split.context };
  }
  return prompt;
}
