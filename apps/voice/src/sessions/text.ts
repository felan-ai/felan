import { readAskUserForm } from '@felan-ai/ext-ask-user/data';
import type { Interaction, Message } from '@felan-ai/session-protocol';

export function stripControls(value: string): string {
  return value.replace(/(?:\u001b[P^_X]|[\u0090\u0098\u009e\u009f])[\s\S]*?(?:\u001b\\|\u009c|$)/gu, '')
    .replace(/(?:\u001b\]|\u009d)[^\u0007\u001b\u009c]*(?:\u0007|\u001b\\|\u009c|$)/gu, '')
    .replace(/(?:\u001b\[|\u009b)[0-?]*[ -/]*[@-~]/gu, '')
    .replace(/\u001b[ -/]*[0-~]/gu, '')
    .replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/gu, '');
}

export function excerpt(value: string | undefined, limit: number): string {
  if (!value) return '';
  let fence: string | undefined;
  let diff = false;
  let output = '';
  for (const raw of stripControls(value).split(/\r?\n/u)) {
    const line = raw.replace(/^(?: {0,3}> ?)+/u, '');
    const marker = /^ {0,3}(`{3,}|~{3,})(.*)$/u.exec(line);
    if (fence) {
      if (marker?.[1]?.startsWith(fence) && !marker[2]?.trim()) fence = undefined;
      continue;
    }
    if (marker) { fence = marker[1]; diff = false; continue; }
    if (/^(?:diff --|@@)/u.test(line)) diff = true;
    if (diff) {
      if (!line.trim()) diff = false;
      continue;
    }
    if (/^(?: {4}|\t|diff --|index [a-f\d]+\.\.[a-f\d]+|@@|[+-]{3} |[+-](?!\s)|(?:new|deleted) file mode |(?:old|new) mode |\\ No newline at end of file)/iu.test(line)) continue;
    const text = line.replace(/`+[^`\n]*`+/gu, '').replace(/[\p{Cc}\p{Cf}\s]+/gu, ' ').trim();
    if (text) output += `${output ? ' ' : ''}${text}`;
    if (output.length > limit) return `${output.slice(0, limit - 1).replace(/[\uD800-\uDBFF]$/u, '').trimEnd()}…`;
  }
  return output;
}

export function rawMessageText(message: Message): string {
  return message.content.flatMap(part => part.type === 'text' ? [part.text] : []).join('\n');
}

export function messageText(message: Message, limit: number): string {
  return excerpt(rawMessageText(message), limit);
}

export function sessionTitle(value: string): string {
  return excerpt(value, 120) || 'Untitled session';
}

export function questionText(item: Interaction): string {
  const { request } = item;
  if (item.authority === 'local-console') return 'This question must be answered in Felan.';
  switch (request.kind) {
    case 'select': {
      const choices = request.choices.slice(0, 20).map((choice, index) => `${index + 1}. ${excerpt(choice.title, 80) || 'Unnamed choice'}`);
      const rest = request.choices.length - choices.length;
      return `${excerpt(request.title, 240)} Choices: ${choices.join('; ')}.${rest ? ` ${rest} more in Felan.` : ''}`.trim();
    }
    case 'confirm': return [excerpt(request.title, 180), excerpt(request.message, 240), 'Choices: Yes or No.'].filter(Boolean).join(' ');
    case 'input': return excerpt(request.title, 240) || 'Text input requested.';
    case 'form': {
      const questions = readAskUserForm(request.form);
      if (!questions) return 'This question must be answered in Felan.';
      const text = questions.map(question => {
        const choices = question.options.slice(0, 20).map((option, index) => `${index + 1}. ${excerpt(option.title, 80) || 'Unnamed choice'}`);
        const rest = question.options.length - choices.length;
        return `${excerpt(question.header, 180)}: ${excerpt(question.question, 240)}${choices.length ? ` Choices: ${choices.join('; ')}.` : ''}${rest ? ` ${rest} more in Felan.` : ''}${question.allowFreeform ? ' Or give your own answer.' : ''}`;
      }).join(' ');
      return `${questions.length > 1 ? `${questions.length} questions. ` : ''}${text}`;
    }
    default: return 'This question must be answered in Felan.';
  }
}
