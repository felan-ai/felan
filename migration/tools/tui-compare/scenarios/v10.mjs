import { idle, keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 20000 } });
const origin = 'http://127.0.0.1:41081';
const reason = 'Read the loopback fixture in the existing browser.';
const hint = '↑/↓ scroll · PgUp/PgDn page · Enter continue · Esc dismiss';
const reply = 'The Chrome request did not grant access.';
const cancelled = '"state":"cancelled"';
const pages = process.env.FELAN_TUI_BROWSER_PAGE_KEYS === '1' ? [
  keys('PageUp'), settle(), screen('page-up'),
  keys('PageDown'), settle(), screen('page-down'),
] : [];
const preamble = [
  'The browser fixture contains a local test page.',
  'It is intended for a browser profile that is already signed in.',
  'The consent form will say why the profile is needed.',
  'It will also explain the permissions Chrome grants.',
  'Only the requested origin belongs to this test.',
  'I will ask for approval before opening the page.',
].join('\n\n');

const scrollReason = [
  'Inspect the loopback fixture in the existing browser.',
  'Scope: Read the page title and fixture documentation.',
  'Context: The page uses a signed-in test browser profile.',
  'Check: The local fixture has a violet bicycle in the title.',
  'Check: The page lists only synthetic test data.',
  'Check: No site outside the fixture is needed.',
  'Result: Report the page title without changing the page.',
].join('\n\n');

function consent(id, steps, { long = false } = {}) {
  return {
    id,
    tools: { rtk: '0.40.0', 'agent-browser': { fixture: 'agent-browser.sh' } },
    fullToolDisplay: true,
    provider: [
      { startDelay: 500, parts: [{ text: preamble }, { tool: 'browser_authorize', id: 'call_browser',
        args: { operation: 'authorize', origin, reason: long ? scrollReason : reason } }], finish: 'tool_calls' },
      { parts: [{ text: reply }] },
    ],
    steps: [
      { resize: [76, 20] },
      { prompt: 'Request approval for the local browser fixture.' },
      until(long ? hint : '→ Allow once'),
      ...steps,
      until(reply), until(cancelled), idle(20000), screen('transcript'),
    ],
  };
}

export default [
  consent('v10-browser-deny', [
    settle(), screen('dialog-76'),
    { resize: [120, 40] }, settle(), screen('dialog-120'),
    keys('Down'), until('→ Always allow'), screen('arrow-down'),
    keys('Up'), until('→ Allow once'),
    keys('d'), until('→ Deny'), screen('filtered-deny'),
    keys('Enter'),
  ]),
  consent('v10-browser-scroll', [
    settle(), screen('text'),
    keys('3'), settle(), screen('ignored-digit'),
    keys('Down'), until('Check: No site outside the fixture is needed.'), screen('line-down'),
    keys('Up'), until('Authorize existing Chrome?'), screen('line-up'),
    ...pages,
    keys('Escape'),
  ], { long: true }),
  consent('v10-browser-dismiss', [settle(), screen('before-dismiss'), keys('Escape')]),
  consent('v10-browser-cancel-action', [
    keys('Down', 'Down'), until('→ Deny'), screen('cancel-action'), keys('Enter'),
  ]),
];
