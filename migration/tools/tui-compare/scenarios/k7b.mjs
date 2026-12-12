const wait = text => ({ wait: { text, timeoutMs: 12000 } });
const settled = { wait: { settle: true, timeoutMs: 4500 } };

const open = [{ prompt: '/dependencies' }, wait('Add-ons')];
const navigation = [
  { checkpoint: 'first-launch' }, ...open, { checkpoint: 'add-ons' },
  { keys: 'Up' }, settled, { checkpoint: 'wrap-up' },
  { keys: 'Down' }, settled, { checkpoint: 'wrap-down' },
];

export const dependencyNavigation = { id: 'm3-dependencies-cancel', steps: [
  ...navigation, { keys: 'Escape' }, settled, { checkpoint: 'closed' },
] };

const slowInstaller = {
  id: 'k7b-dependencies-install',
  fakeMarkitdown: true,
  steps: [
    ...open, { keys: ['Down', 'Down', 'Down'] }, settled, { checkpoint: 'missing' },
    { keys: 'i' }, wait('Installing MarkItDown'), wait('Escape cancels this setup job'),
    { keys: 'Escape' }, wait('Setup cancellation requested.'), wait('installing…'),
    wait('installed by Felan'), settled, { checkpoint: 'installed' },
    { keys: 'Escape' }, settled, { checkpoint: 'closed' },
  ],
};

export default [{
  id: 'k7b-dependencies',
  steps: [
    ...navigation,
    { keys: ['Down', 'd'] }, wait('turned off'), wait('e turn on'), settled, { checkpoint: 'disabled' },
    { keys: 'e' }, wait('d turn off'), settled, { checkpoint: 're-enabled' },
    { keys: 'Escape' }, settled, { checkpoint: 'closed' },
  ],
}, slowInstaller, {
  id: 'k7b-login',
  steps: [
    { prompt: '/login m1' }, wait('Enter API key'), settled, { checkpoint: 'key-prompt' },
    { prompt: 'fixture-key' }, wait('Authentication saved.'), settled, { checkpoint: 'signed-in' },
  ],
}];
