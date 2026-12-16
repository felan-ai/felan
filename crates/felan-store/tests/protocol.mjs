import { createInterface } from 'node:readline';
import {
  parseClientEnvelope,
  parseInteraction,
  parseServerEnvelope,
  validateInteractionAnswer,
} from '../../../original/packages/session-protocol/dist/index.js';
const parsers = {
  client: parseClientEnvelope,
  response: parseServerEnvelope,
  interaction: parseInteraction,
  answer: validateInteractionAnswer,
};
for await (const line of createInterface({ input: process.stdin })) {
  try {
    const [method, ...args] = JSON.parse(line);
    console.log(JSON.stringify({ value: parsers[method](...args) }));
  } catch (e) {
    console.log(JSON.stringify({ error: e.message, code: e.code }));
  }
}
