import { readFileSync } from 'node:fs';
import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const until = text => ({ wait: { text, timeoutMs: 4500 } });
const idle = () => ({ wait: { idle: true, timeoutMs: 8000 } });
const pane = (checkpoint, marker) => [...(marker ? [until(marker)] : [settle(3500)]), screen(checkpoint)];
const draft = text => `\n ${text}`;
const clear = () => keys('C-c');
const clearLine = () => keys('Escape', 'C-e', 'C-u');
const reply = text => ({ parts: [{ text }] });
const paste = text => ({ text: `\x1b[200~${text}\x1b[201~` });
const turn = (prompt, answer) => [{ prompt }, until(answer), idle()];
const fd = readFileSync(new URL('./v13/fd.mjs', import.meta.url), 'utf8');
const files = {
  '.fdignore': 'cobalt-ignored.tmp\n',
  '.field-hidden.md': 'Private fixture note.\n',
  'cobalt-ignored.tmp': 'Excluded from the fuzzy listing.\n',
  'comet.md': 'A root note.\n',
  'field/cobalt-seed.md': 'A draft with a space in its name after fixture setup.\n',
  'field/coral.md': 'Another draft.\n',
  'field/deep/compass.md': 'A nested note.\n',
};

const fileCompletion = {
  id: 'v13-at-files',
  files,
  tools: { fd: { script: `exec node --input-type=module - "$@" <<'JS'\n${fd}JS` } },
  steps: [
    { prompt: `!!mv field/cobalt-seed.md 'field/cobalt draft.md' && fd --base-directory . --max-depth 1 -- '' >/dev/null && printf '%s\\n' 'Workspace ready.'` },
    // Warm the shell stub and Node before the completion provider's bounded lookup.
    { wait: { text: '\n Workspace ready.', timeoutMs: 30000 } }, idle(),
    { text: '@' }, until(`\n @ \n${'─'.repeat(120)}\n`), ...pane('at-menu', '.field-hidden.md'),
    { text: 'co' }, ...pane('two-letter-filter', '→ comet.md'),
    clearLine(), { text: '@field/' }, ...pane('scoped-menu', '→ deep/'),
    { text: 'co' }, ...pane('scoped-filter', '→ coral.md'),
    keys('Down'), ...pane('move-down', '→ cobalt draft.md'),
    keys('Down'), until('→ compass.md'),
    keys('Tab'), ...pane('tab-inserts-file', draft('@field/deep/compass.md')),
    clearLine(), { text: '@field/cob' }, until('→ cobalt draft.md'),
    keys('Enter'), ...pane('enter-inserts-quoted-file', draft('@"field/cobalt draft.md"')),
    clearLine(), { text: '@field/cor' }, until('→ coral.md'),
    keys('Escape'), ...pane('escape-keeps-prefix'),
  ],
};

const pathCompletion = {
  id: 'v13-plain-paths',
  files: { 'atlas.txt': 'At the root.\n', 'field/fern.txt': 'In the child directory.\n' },
  steps: [
    { prompt: `!!printf '%s\\n' 'Home fixture' > "$HOME/harbor.txt" && printf '%s\\n' 'Home ready.'` },
    until('\n Home ready.'), idle(),
    { text: 'Read ./' }, keys('Tab'), ...pane('dot-menu', 'atlas.txt'),
    { text: 'at' }, settle(3500), keys('Tab'), ...pane('tab-completes-prefix', draft('Read ./atlas.txt')),
    clearLine(), { text: 'Read ~/' }, keys('Tab'), ...pane('home-completion', draft('Read ~/harbor.txt')),
    clearLine(), { prompt: '/cwd field' }, settle(3500),
    { text: 'Read ../' }, keys('Tab'), ...pane('parent-menu', 'atlas.txt'),
    { text: 'at' }, settle(3500), keys('Tab'), ...pane('parent-completion', draft('Read ../atlas.txt')),
  ],
};

const slashCompletion = {
  id: 'v13-slash-completion',
  steps: [
    { text: '/' }, ...pane('command-menu', 'Open settings menu'),
    { text: 'rem' }, ...pane('command-filter', 'Share sessions and manage the Felan connection'),
    keys('Tab'), { text: 'sh' }, ...pane('argument-menu', 'share on-request'),
    keys('Down', 'Enter'), ...pane('argument-inserted', draft('/remote share on-request')),
    clearLine(), { text: '/tas' }, ...pane('extension-command', 'View session tasks and their dependency graph'),
    keys('Tab'), ...pane('extension-inserted', draft('/tasks')),
  ],
};

const editing = {
  id: 'v13-editor-edit-and-history',
  provider: [reply('First editor reply.'), reply('Second editor reply.'), {
    parts: [{ text: 'The draft turn has started.' }, { text: ' The draft turn finished.', after: 'finish-draft' }],
  }],
  steps: [
    { text: 'first amber' }, keys('C-j'), { text: 'second blue' },
    ...pane('newline', '\n first amber\n second blue'),
    keys('M-b'), { text: 'dark ' }, ...pane('word-left', draft('second dark blue')),
    keys('C-a', 'DC'), ...pane('line-start-and-delete', draft('econd dark blue')),
    keys('C-e', 'C-w'), ...pane('kill-word'),
    keys('C-y'), ...pane('yank-word', draft('econd dark blue')),
    keys('C-_'), ...pane('undo-yank'),
    keys('Up', 'C-e'), { text: ' glow' }, ...pane('line-up-and-end', draft('first amber glow')),
    clear(), ...turn('Remember amber.', 'First editor reply.'), ...turn('Remember blue.', 'Second editor reply.'),
    { text: 'unfinished violet' }, keys('C-a', 'Up'), ...pane('history-newest'),
    keys('Up'), ...pane('history-older'), keys('Down'), ...pane('history-forward'),
    keys('Down'), ...pane('history-restores-draft', draft('unfinished violet')),
    clear(), { prompt: 'Hold this editor turn.' }, until('The draft turn has started.'),
    { text: 'Keep writing during the turn.' }, until(draft('Keep writing during the turn.')),
    { release: 'finish-draft' }, until('The draft turn finished.'), idle(),
    ...pane('draft-after-turn', draft('Keep writing during the turn.')),
  ],
};

const longPaste = `${'amber note '.repeat(103)}paste ends here.`;
const pasting = {
  id: 'v13-editor-paste',
  provider: [reply('The pasted draft arrived.')],
  steps: [
    paste('pasted line one\npasted line two\npasted line three'),
    ...pane('multiline-paste', '\n pasted line one\n pasted line two\n pasted line three'),
    keys('C-j'), paste(longPaste), ...pane('large-paste-marker', '[paste #1 1149 chars]'),
    keys('BSpace'), ...pane('marker-deleted'),
    keys('C-_'), ...pane('marker-restored', '[paste #1 1149 chars]'),
    { text: ' End.' }, keys('Enter'), until('The pasted draft arrived.'), idle(),
    ...pane('expanded-on-submit', 'paste ends here. End.'),
  ],
};

const question = {
  id: 'v13-ask-user-overlay',
  provider: [{
    startDelay: 500, finish: 'tool_calls', parts: [{
      tool: 'ask_user', id: 'call_overlay', args: {
        question: 'Which fixture route should we take?',
        context: [
          'Both routes begin at the same station.',
          'The lakeside route passes the boathouse.',
          'The ridge route passes the watchtower.',
          'The finish is at the green gate.',
        ].join('\n'),
        options: [{ title: 'Lakeside' }, { title: 'Ridge' }],
        allowFreeform: false, allowComment: true,
      },
    }],
  }, reply('The route and comment arrived.')],
  steps: [
    { prompt: '/settings' }, until('Ask User display'),
    { text: 'Ask User display' }, keys('Enter'), until('Render questions inline or in a centered overlay'),
    keys('Enter'), until('Display preferences saved.'),
    keys('Escape'), until('Ask User display        open'), keys('Escape'), settle(3500),
    { prompt: 'Ask me to choose a route.' }, ...pane('question-open', 'Context (4 lines)'),
    keys('M-o'), ...pane('question-hidden', 'ask_user hidden'),
    keys('M-o'), ...pane('question-reopened', 'alt+o hide'),
    keys('C-e'), ...pane('context-expanded', 'The finish is at the green gate.'),
    keys('Down'), until('→ 2. Ridge'), keys('C-g'), ...pane('comment-enabled', '[✓] Add extra context'),
    keys('Enter'), ...pane('comment-editor', 'Optional comment'),
    { text: 'Use the watchtower as a meeting point.' }, keys('Enter'),
    until('The route and comment arrived.'), idle(),
    ...pane('answer-and-comment', 'Ridge — Use the watchtower as a meeting point.'),
  ],
};

const sessionPicker = {
  id: 'v13-session-picker',
  legacy: [
    { id: 'v13-kept', title: 'Harbor archive', prompt: 'The harbor note stays.', timestamp: '2022-01-02T03:04:05.000Z' },
    { id: 'v13-deleted', title: 'Ridge archive', prompt: 'The ridge note can go.', timestamp: '2022-09-02T03:04:05.000Z' },
  ],
  steps: [
    { prompt: '/sessions' }, until('Ridge archive'),
    { text: '"Ridge archive"' }, until('› Ridge archive'), keys('Enter'), until('The ridge note can go.'), idle(),
    { prompt: '/sessions' }, until('Harbor archive'),
    { text: '"Harbor archive"' }, ...pane('search-selects-archive', '› Harbor archive'),
    keys('C-r'), ...pane('rename-requires-resume', 'Resume this session before renaming it.'),
    keys('Enter'), until('The harbor note stays.'), idle(),
    { prompt: '/sessions' }, until('› Harbor archive'), keys('C-r'), until('Session name'),
    keys('C-u'), { text: 'Renamed harbor note' }, keys('Enter'),
    ...pane('renamed-after-resume', 'Session name set: Renamed harbor note'),
    { prompt: '/sessions' }, until('Renamed harbor note'),
    { text: '"Ridge archive"' }, until('› Ridge archive'), keys('C-d'),
    ...pane('delete-confirmation', 'Delete session?'), keys('Enter'),
    until('Session deleted'), { prompt: '/sessions' }, until('› Renamed harbor note'),
    { text: '"Ridge archive"' }, ...pane('deleted-archive-absent', 'No matching sessions.'),
  ],
};

const sessionTree = {
  id: 'v13-session-tree-views',
  provider: [reply('The root answer.'), reply('The original route answer.'), reply('The alternate route answer.')],
  steps: [
    ...turn('Leave a root note.', 'The root answer.'),
    ...turn('Take the original route.', 'The original route answer.'),
    { prompt: '/tree' }, until('Session Tree'),
    { text: 'the root answer' }, until('Type to search: the root answer'), keys('Enter'),
    until('No summary'), keys('Enter'), settle(3500),
    ...turn('Take the alternate route.', 'The alternate route answer.'),
    { prompt: '/tree' }, ...pane('branches-open', 'assistant: The original route answer.'),
    keys('M-Left'), until('› ├⊟ • user: Take the alternate route.'),
    keys('M-Left'), ...pane('branch-folded', '› ├⊞ • user: Take the alternate route.'),
    keys('M-Right'), ...pane('branch-unfolded', 'assistant: The alternate route answer.'),
    keys('C-a'), ...pane('all-filter', ') [all]'),
    keys('C-t'), ...pane('no-tools-filter', ') [no-tools]'),
    keys('C-u'), ...pane('user-filter', ') [user]'),
    { text: 'take the original route' }, until('Type to search: take the original route'),
    keys('L'), until('Label (empty to remove):'), { text: 'Ridge branch' }, keys('Enter'),
    ...pane('label-saved', '[Ridge branch]'),
    keys('C-l'), ...pane('label-filter', ') [labeled]'),
  ],
};

const queuedMessages = {
  id: 'v13-live-queue',
  provider: [{
    parts: [{ text: 'The queue fixture is running.' }, { text: ' Unexpected answer.', after: 'never' }],
  }],
  steps: [
    { prompt: 'Hold this reply for the queue.' }, until('The queue fixture is running.'),
    { prompt: 'Steer toward the harbor.' }, until('Steering: Steer toward the harbor.'),
    { text: 'Follow up with the ridge.' }, keys('C-q'), until('Follow-up: Follow up with the ridge.'),
    { text: 'Keep this unfinished note.' }, until(draft('Keep this unfinished note.')),
    keys('M-Up'), until('Restored 2 queued messages to editor'),
    keys('Escape'), until('Interrupted'), idle(),
    ...pane('cancelled-with-restored-queue', '\n Steer toward the harbor.\n\n Follow up with the ridge.\n\n Keep this unfinished note.'),
  ],
};

const mouse = (button, column, row, end = 'M') => ({ text: `\x1b[<${button};${column};${row}${end}` });
const mouseInput = {
  id: 'v13-mouse-input',
  provider: [reply(Array.from({ length: 44 }, (_, index) => `Line ${index + 1}: the notebook is on the shelf.`).join('\n') +
    '\nEnd of the mouse transcript.')],
  steps: [
    ...turn('Fill the transcript for the mouse check.', 'End of the mouse transcript.'),
    screen('at-transcript-end'),
    mouse(64, 10, 12), ...pane('wheel-up', 'Line 9: the notebook is on the shelf.'),
    keys('C-End'), ...pane('back-at-end', 'End of the mouse transcript.'),
    { text: 'amber blue' }, until(draft('amber blue')),
    mouse(0, 8, 38), mouse(0, 8, 38, 'm'),
    { text: 'green ' }, ...pane('click-sets-editor-cursor', draft('amber green blue')),
  ],
};

export const original = [fileCompletion, pathCompletion, slashCompletion, editing, pasting, sessionPicker, queuedMessages];
// These two name rows and cells of the screen. The larger hosts add tree entries and footer lines, so they hold on the original host only.
export const m1 = [sessionTree, mouseInput];
export const k4 = [];
export const full = [];
// The Working spinner can differ at question-reopened even when the overlay matches.
export const pending = [question];
