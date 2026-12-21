import { readAskUserForm } from '@felan-ai/ext-ask-user/data';
import type { Interaction } from '@felan-ai/session-protocol';
import { excerpt } from './text.js';

export interface VoiceQuestion {
  number: number;
  title: string;
  detail?: string;
  options?: { number: number; title: string; description?: string }[];
  multiple?: boolean;
  text?: boolean;
  more_in_felan?: number;
}

function optionsFor(options: readonly { title: string; description?: string }[]) {
  return {
    options: options.slice(0, 20).map((option, index) => ({ number: index + 1, title: excerpt(option.title, 200) || 'Unnamed choice',
      ...(option.description === undefined ? {} : { description: excerpt(option.description, 200) }) })),
    ...(options.length > 20 ? { more_in_felan: options.length - 20 } : {}),
  };
}

export function voiceQuestions(interaction: Interaction): VoiceQuestion[] | undefined {
  if (interaction.authority === 'local-console') return undefined;
  const { request } = interaction;
  switch (request.kind) {
    case 'select': return [{ number: 1, title: excerpt(request.title, 200), ...optionsFor(request.choices), multiple: request.multiple }];
    case 'confirm': return [{ number: 1, title: excerpt(request.title, 200), detail: excerpt(request.message, 600),
      options: [{ number: 1, title: 'Yes' }, { number: 2, title: 'No' }], multiple: false }];
    case 'input': return [{ number: 1, title: excerpt(request.title, 200), text: true }];
    case 'form': return readAskUserForm(request.form)?.map((question, index) => ({
      number: index + 1, title: excerpt(question.header, 200), detail: excerpt([question.question, question.context].filter(Boolean).join(' '), 600),
      ...(question.options.length ? optionsFor(question.options) : {}), multiple: question.allowMultiple, text: question.allowFreeform,
    }));
    default: return undefined;
  }
}
