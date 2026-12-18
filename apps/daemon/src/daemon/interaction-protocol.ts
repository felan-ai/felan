import { parseUiForm, type Interaction, type InteractionAnswer } from '@felan-ai/session-protocol';
import type { DeepReadonly } from './control-store.js';

export function interactionForProtocol(interaction: DeepReadonly<Interaction>): Interaction {
  const request = interactionRequestForProtocol(interaction.request);
  return interaction.state === 'answered'
    ? { ...interaction, request, result: interactionAnswerForProtocol(interaction.result) }
    : { ...interaction, request };
}

function interactionRequestForProtocol(request: DeepReadonly<Interaction['request']>): Interaction['request'] {
  switch (request.kind) {
    case 'select': return { ...request, choices: [...request.choices] };
    case 'tool_approval': return { ...request, options: [...request.options] };
    case 'form': return { ...request, form: parseUiForm(request.form) };
    default: return request;
  }
}

function interactionAnswerForProtocol(answer: DeepReadonly<InteractionAnswer>): InteractionAnswer {
  switch (answer.kind) {
    case 'select': return { ...answer, choices: [...answer.choices] };
    case 'form': return { ...answer, values: Object.fromEntries(Object.entries(answer.values)
      .map(([key, value]) => [key, typeof value === 'object' ? [...value] : value])) };
    default: return answer;
  }
}
