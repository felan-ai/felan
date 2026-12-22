import type { ElicitationPropertySchema, ElicitationSchema } from '@agentclientprotocol/sdk/unstable';
import { encodeAskUserFormAnswer, readAskUserForm, type AskUserQuestion, type AskUserQuestionAnswer } from '@felan-ai/ext-ask-user/data';
import type { UiForm, UiFormAnswer } from '@felan-ai/session-protocol';
import { uiText } from '../client/ui.js';

const MAX_ATTEMPTS = 3;

type Elicit = (message: string, schema: ElicitationSchema) => Promise<Record<string, unknown> | null | undefined>;

/**
 * Presents an ask-user form as one elicitation, with the client's own accept and decline as its actions.
 * Returns undefined when the form is not an ask-user form, and null when the user declines.
 */
export async function elicitAskUser(form: UiForm, elicit: Elicit): Promise<UiFormAnswer | null | undefined> {
  const questions = readAskUserForm(form);
  if (!questions) return undefined;
  const single = questions.length === 1 ? questions[0]! : undefined;
  const message = uiText(single ? [single.question, single.context].filter(Boolean).join('\n\n')
    : 'Answer the questions. Leave a question empty to skip it.');
  const schema = askUserElicitationSchema(questions);
  for (let attempt = 0; attempt < MAX_ATTEMPTS; attempt++) {
    const content = await elicit(attempt ? `An answer is required, or decline.\n\n${message}` : message, schema);
    if (!content) return null;
    const answers = questions.map(question => readAnswer(question, content));
    if (answers.some(answer => answer.response !== null)) return encodeAskUserFormAnswer(form, answers);
  }
  return null;
}

/** @internal */
export function askUserElicitationSchema(questions: readonly AskUserQuestion[]): ElicitationSchema {
  const properties: Record<string, ElicitationPropertySchema> = Object.create(null);
  const required: string[] = [];
  for (const question of questions) {
    const title = uiText(question.header);
    const details = questions.length === 1 ? {} : { description: uiText([question.question, question.context].filter(Boolean).join('\n\n')) };
    if (!question.options.length) {
      properties[question.id] = { type: 'string', title, ...details };
      if (questions.length === 1) required.push(question.id);
      continue;
    }
    const options = question.options.map(option => ({ const: option.title, title: uiText(option.title),
      ...(option.description === undefined ? {} : { description: uiText(option.description) }) }));
    properties[question.id] = question.allowMultiple
      ? { type: 'array', title, ...details, items: { anyOf: options }, maxItems: options.length }
      : { type: 'string', title, ...details, oneOf: options };
    if (question.allowFreeform) properties[otherKey(question)] = { type: 'string', title: 'Other', description: 'Write your own answer, or add to your choice.' };
    else {
      if (question.allowComment) properties[otherKey(question)] = { type: 'string', title: 'Comment (optional)' };
      if (questions.length === 1) required.push(question.id);
    }
  }
  return { type: 'object', properties, required };
}

// Clients built around omp recognize this suffix and let Enter skip the field once an option is chosen.
function otherKey(question: AskUserQuestion): string { return `${question.id}__other`; }

function readAnswer(question: AskUserQuestion, content: Record<string, unknown>): AskUserQuestionAnswer {
  const answer = (response: AskUserQuestionAnswer['response']) => ({ questionId: question.id, response });
  const text = (key: string) => { const value = content[key]; return typeof value === 'string' ? value.trim() : ''; };
  if (!question.options.length) {
    const written = text(question.id);
    return answer(written ? { kind: 'freeform', text: written } : null);
  }
  const value = content[question.id];
  const selections = (Array.isArray(value) ? value : [value]).filter((item): item is string => typeof item === 'string' && item !== '');
  const written = text(otherKey(question));
  if (!selections.length) return answer(written && question.allowFreeform ? { kind: 'freeform', text: written } : null);
  if (!written) return answer({ kind: 'selection', selections });
  if (question.allowComment) return answer({ kind: 'selection', selections, comment: written });
  return answer({ kind: 'freeform', text: `${selections.join(', ')}\n\n${written}` });
}
