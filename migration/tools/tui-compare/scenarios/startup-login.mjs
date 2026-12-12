const wait = text => ({ wait: { text, timeoutMs: 12000 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };
const checkpoint = label => ({ checkpoint: label });
const draft = 'Keep this initial draft unsent.';
const enterKey = [wait('Enter API key'), settled, checkpoint('key-prompt'), { prompt: 'local-fixture' },
  wait('New session started'), settled, checkpoint('draft-restored'), { keys: 'Enter' }, wait('Received the saved draft.'), settled, checkpoint('submitted')];
export default [
  { id: 'startup-login-success', steps: [checkpoint('first-launch'), { keys: ['Down', 'Enter'] }, wait('Select provider to configure'),
    { prompt: 'm1' }, ...enterKey] },
  { id: 'startup-login-retry', steps: [checkpoint('first-launch'), { keys: 'Escape' }, wait('No model is available.'), settled,
    checkpoint('cancelled'), { keys: ['C-a', 'C-k'] }, { prompt: '/login m1' }, ...enterKey] },
].map(s => ({ ...s, readyBeforeSession: 'Select authentication method:', initialMessage: draft,
  provider: [{ parts: [{ text: 'Received the saved draft.' }] }] }));
