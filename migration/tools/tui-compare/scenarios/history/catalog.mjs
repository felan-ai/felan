import { keys, screen } from '../../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const wait = text => ({ wait: { text, timeoutMs: 20000 } });
const childModel = 'history-child';
const rootPrompt = 'Read the root history notes from the fixture file.';
const rootReady = 'The root has read the fixture.';
const rootReply = 'The live root appended this reply.';
const childPrompt = 'Collect the child history notes from the fixture file.';
const childReady = 'The child has read the fixture.';
const childReply = 'The live child appended this reply.';
const settings = { builtinExtensions: { powerline: false }, compaction: { enabled: false } };
const readHistory = model => ({ model, finish: 'tool_calls', parts: Array.from({ length: 255 }, (_, index) => ({
  tool: 'read', id: `tool_history_${index}`, args: { path: 'fixture.txt' },
})) });
const fixture = { 'fixture.txt': 'The history fixture contains a violet notebook.\n' };

export const root = {
  id: 'history-live-root',
  tools: {},
  files: fixture,
  model: { settings },
  provider: [readHistory('script'), { parts: [{ text: rootReady }, { text: ` ${rootReply}`, after: 'root-reply' }] }],
  steps: [
    { prompt: rootPrompt }, wait(rootReady),
    { prompt: '/history' }, { release: 'root-reply' }, wait(rootReply),
    keys('C-Home'), wait(rootPrompt),
    keys('C-End'), wait(rootReply), screen('latest'),
  ],
};

export const child = {
  id: 'history-live-child',
  files: fixture,
  tools: {},
  model: { settings, extraModels: [{ id: childModel, name: 'History child' }] },
  provider: [
    { model: 'script', finish: 'tool_calls', parts: [{ tool: 'Agent', id: 'tool_history_child', args: {
      prompt: childPrompt, description: 'Read the history notes', subagent_type: 'general', model: `m1/${childModel}`,
    } }] },
    { model: 'script', parts: [{ text: 'The history child is working.' }] },
    readHistory(childModel),
    { model: childModel, parts: [{ text: childReady }, { text: ` ${childReply}`, after: 'child-reply' }] },
    { model: 'script', parts: [{ text: 'The parent received the notes.' }] },
  ],
  steps: [
    { prompt: 'Start a child to check the history notes.' }, wait('● general'),
    keys('M-a'), wait('Viewing general'), wait(childReady),
    keys('Escape'), wait('● general'), keys('M-a'), wait('Viewing general'),
    { release: 'child-reply' }, wait(childReply),
    keys('Home'), wait(childPrompt),
    keys('End'), wait(childReply), screen('latest'),
    keys('Escape'), wait('The parent received the notes.'),
  ],
};
