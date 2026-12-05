const wait = text => ({ wait: { text, timeoutMs: 12000 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };

const dependencyChecklist = {
  id: 'k7b-dependencies',
  fakeMarkitdown: true,
  steps: [
    { checkpoint: 'first-launch' },
    { prompt: '/dependencies' }, wait('Manage optional extensions'),
    { keys: 'Down' }, settled, { checkpoint: 'navigated' },
    { keys: 'Escape' }, settled, { checkpoint: 'dismissed' },
    { prompt: '/dependencies' }, wait('Manage optional extensions'),
    { keys: ['Down', 'Down', 'Down', 'Down', 'Space'] }, settled, { checkpoint: 'checked' },
    { keys: 'Enter' }, wait('Apply extension changes?'),
  ],
};

export const dependencyNavigation = { ...dependencyChecklist, id: 'm3-dependencies-cancel', steps: [...dependencyChecklist.steps,
  settled, { checkpoint: 'confirmation' }, { keys: 'Escape' }, settled, { checkpoint: 'cancelled' },
] };

export default [{ ...dependencyChecklist, steps: [...dependencyChecklist.steps,
  { keys: ['Down', 'Enter'] }, wait('MarkItDown: installed'), settled, { checkpoint: 'installed' },
],
}, {
  id: 'k7b-login',
  steps: [
    { prompt: '/login m1' }, wait('Enter API key'), settled, { checkpoint: 'key-prompt' },
    { prompt: 'fixture-key' }, wait('Authentication saved.'), settled, { checkpoint: 'signed-in' },
  ],
}];
