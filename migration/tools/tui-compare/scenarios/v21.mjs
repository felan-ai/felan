import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 15000 } });

export const original = [{
  id: 'v21-voice-setup-without-login',
  steps: [
    { text: '/voi' }, until('Start, stop, or set up voice'), screen('voice-command'),
    keys('Escape', 'C-e', 'C-u'),
    { text: '/voice setup' }, keys('Enter', 'Enter'), until('Voice setup'), until('not signed in'), screen('voice-models-without-login'),
    keys('Escape'), settle(), screen('voice-setup-closed'),
  ],
}];
