import { keys, screen, settle } from '../../../../scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const idle = () => ({ wait: { idle: true, timeoutMs: 20000 } });
const call = (tool, args) => ({ parts: [{ id: `call_${tool}`, tool, args }], finish: 'tool_calls' });
const reply = text => ({ parts: [{ text }] });
const entryReply = call('enter_prewalk', {});
entryReply.startDelay = 500;
entryReply.parts[0].after = 'enter-prewalk';

const plan = '# Violet notebook plan\n\n1. Read the notes on the shelf.\n2. Check the index against the notes.';
const decisions = {
  approve: [keys('Enter'), until('Exit Plan Mode · Approve plan')],
  feedback: [keys('Down', 'Enter'), until('Feedback'), screen('feedback-editor'),
    { prompt: 'Check the index first.' }, until('Exit Plan Mode · Provide feedback')],
  cancel: [keys('Down', 'Down', 'Enter'), until('Exit Plan Mode · Cancel Prewalk')],
};

export default Object.entries(decisions).map(([decision, input]) => ({
  id: `prewalk-review-${decision}`,
  legacy: {
    id: '01900000-0000-7000-8000-012345678900',
    title: 'Notebook planning',
    prompt: 'Start a plan for the violet notebook.',
  },
  taskFixture: true,
  fixtureCredential: true,
  tools: { git: { script: 'exit 128' } },
  model: { modelId: 'gpt-6-sol', reasoning: true },
  provider: [
    entryReply,
    call('TaskCreate', { title: 'Compare the notebook and index' }),
    call('TaskUpdate', { task_id: 'T-AABB01', status: 'in_progress' }),
    call('exit_plan_mode', { plan }),
    ...(decision === 'cancel' ? [] : [reply('The planner received your decision.'), reply('The planner is standing by.')]),
  ],
  steps: [
    { prompt: '/resume' }, until('Notebook planning'), keys('Enter'), until('Start a plan for the violet notebook.'),
    // The form does not refresh powerline. Let the turn-start refresh finish before releasing the tool call.
    { prompt: 'Plan the violet notebook review.' }, until('ctx 11k/128k'), until('Est. Savings(7d): $0.00'),
    { release: 'enter-prewalk' }, until('Continue without Prewalk'), until('ctx 11k/128k'),
    settle(), screen('entry'), keys('Enter'),
    until('Review Prewalk plan'), until('Violet notebook plan'), settle(), screen('review'),
    ...input,
    ...(decision === 'cancel' ? [] : [until('The planner is standing by.')]),
    idle(), { prompt: '/prewalk status' }, until(decision === 'feedback' ? 'Prewalk: planning' : 'Prewalk: idle'),
  ],
}));
