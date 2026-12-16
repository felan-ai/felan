import { keys, screen } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';
import { child as liveChildHistory } from './history/catalog.mjs';

const until = text => ({ wait: { text, timeoutMs: 12000 } });
const idle = () => ({ wait: { idle: true, timeoutMs: 12000 } });
const release = gate => ({ release: gate });
const reply = (text, model = 'script', after) => ({ model, parts: [{ text, after }] });
const call = (tool, args, model = 'script', after) => ({ model, parts: [{ id: `call_${tool}`, tool, args, after }], finish: 'tool_calls' });

const child = 'fixture-child';
const startChild = call('Agent', { prompt: 'Check the violet notebook.', description: 'Check the notebook', subagent_type: 'general', model: `m1/${child}` });
const parentReply = 'The notebook check is in progress.';
const childReply = 'The violet notebook is on the shelf.';
const start = [{ prompt: 'Ask a subagent to check the notebook.' }, until(parentReply), until('● general')];
const open = [keys('M-a'), until('Viewing general')];
const finish = text => [until(text), idle(), screen('parent-result')];
const agents = (id, steps, scripts, files) => ({ id, steps, provider: [startChild, ...scripts], files, model: { extraModels: [{ id: child, name: 'Notebook worker' }] } });

export default [
  liveChildHistory,
  agents('k6-subagent-complete', [
    ...start, until('Memory: 1 pending'),
    // While the parent is working, its spinner sits directly above the editor's top border.
    until(`\n\n${'─'.repeat(120)}\n`), screen('rail'),
    ...open, until('Check the violet notebook.'), screen('navigator'), keys('Escape'),
    release('child'), ...finish('The parent received the shelf location.'),
    ...open, until(childReply), screen('completed-navigator'),
  ], [reply(parentReply), reply(childReply, child, 'child'), reply('The parent received the shelf location.')]),
  agents('k6-subagent-steer', [
    // The child must have sent its first request before the steer. A steer that reaches a child that is still starting
    // takes another path, on which the original prints "Session unavailable (running)."
    ...start, ...open, until('thinking…'), keys('Enter'), { text: 'Check the blue notebook instead.' }, keys('Enter'),
    until('Message sent to general.'), screen('steer-accepted'), release('tool'),
    until('The blue notebook is on the desk.'), until('Check the blue notebook instead.'), screen('steered-result'),
    keys('Escape'), ...finish('The parent received the revised location.'),
  ], [reply(parentReply), call('read', { path: 'notebook.txt' }, child, 'tool'), reply('The blue notebook is on the desk.', child), reply('The parent received the revised location.')],
  { 'notebook.txt': 'A blue notebook.\n' }),
  agents('k6-subagent-cancel', [
    ...start, ...open, keys('x'), until('Stopped general.'), screen('stopped-navigator'), keys('Escape'),
    ...finish('The parent received the stopped status.'),
  ], [reply(parentReply), reply(childReply, child, 'never'), reply('The parent received the stopped status.')]),
  agents('k6-parent-cancel', [
    ...start, keys('Escape'), until('Interrupted'), screen('interrupted-parent'),
    ...open, until('● general'), screen('running-child'), keys('Escape'),
    release('child'), ...finish('The parent received the shelf location after interruption.'),
  ], [{ model: 'script', parts: [{ text: parentReply }, { text: 'Parent reply should not finish.', after: 'never' }] }, reply(childReply, child, 'child'), reply('The parent received the shelf location after interruption.')]),
  {
    id: 'k6-fusion-review',
    model: {
      extraModels: [{ id: 'panel-a', name: 'Panel A' }, { id: 'panel-b', name: 'Panel B' }],
      settings: { extensionConfig: { fusion: { participants: ['m1/panel-a', 'm1/panel-b'], fusionModel: 'm1/script' } } },
    },
    provider: [reply('Take the violet path.', 'panel-a'), reply('Take the blue path.', 'panel-b'), reply('The paths differ in color.')],
    steps: [
      { prompt: '/fusion Which path should we take?' }, until('Compare independent answers?'),
      screen('approval'), keys('Enter'), until('Run participants and compare'), keys('Enter'), until('Fusion review'),
      until('The paths differ in color.'), screen('review'), keys('Escape'), idle(),
    ],
  },
];
