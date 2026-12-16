import { keys, screen, settle } from '../../../../original/scripts/tui-parity/scenarios/helpers.mjs';

const stable = () => settle(3500);
const until = text => ({ wait: { text, timeoutMs: 20000 } });
const command = (prompt, marker) => [{ prompt }, until(marker), stable()];
const turn = (prompt, marker) => [{ prompt }, until(marker), { wait: { idle: true, timeoutMs: 20000 } }];
const replies = (...texts) => texts.map(text => ({ parts: [{ text }] }));

export default [
  {
    id: 'session-tree',
    steps: [
      ...turn('Ask about the common root.', 'Shared root answer.'),
      ...turn('Follow the original path.', 'Original path answer.'),
      ...command('/tree', 'Session Tree'), screen('linear'),
      { text: 'shared root answer' }, until('Type to search: shared root answer'), keys('Enter'),
      until('No summary'), screen('branch-choice'), keys('Enter'), stable(), screen('rewound'),
      ...turn('Follow the alternate path.', 'Alternate path answer.'),
      ...command('/tree', 'Session Tree'), until('• assistant: Alternate path answer.'), screen('two-branches'),
      { text: 'original path answer' }, until('Type to search: original path answer'), keys('Enter'),
      until('No summary'), keys('Enter'), until('Follow the original path.'), stable(), screen('restored'),
      ...command('/tree', 'Session Tree'), until('• assistant: Original path answer.'), screen('original-branch-active'),
    ],
    provider: replies('Shared root answer.', 'Original path answer.', 'Alternate path answer.'),
  },
  {
    id: 'session-fork',
    steps: [
      ...turn('Keep this first turn.', 'The first reply stays.'),
      ...turn('Edit this earlier prompt.', 'The second reply stays in the source.'),
      ...turn('Leave this last turn behind.', 'The last reply stays in the source.'),
      ...command('/fork', 'Fork before user message'), screen('fork-picker'),
      { text: 'Edit this earlier prompt.' }, until('1. Edit this earlier prompt.'), keys('Enter'),
      until('The first reply stays.'), stable(), screen('forked-with-draft'),
      keys('C-u'), ...turn('Submit a revised prompt.', 'The fork has its own reply.'), screen('forked-answer'),
    ],
    provider: replies('The first reply stays.', 'The second reply stays in the source.', 'The last reply stays in the source.', 'The fork has its own reply.'),
  },
  {
    id: 'session-rename',
    steps: [
      ...turn('Leave a note to rename.', 'A note with a new title.'),
      // The input starts with the current name and the cursor behind it (Pi 1.8.0), so the old name is removed first.
      ...command('/rename', 'Session name'), screen('name-input'), keys('C-u'),
      { text: 'Renamed note' }, keys('Enter'), until('Session name set: Renamed note'), stable(), screen('renamed'),
      ...command('/sessions', 'Resume Session'), until('› Renamed note'), screen('renamed-list-row'),
    ],
    provider: replies('A note with a new title.'),
  },
  {
    id: 'session-resume-list',
    titles: ['Leave a note for the picker.'],
    steps: [
      ...turn('Leave a note for the picker.', 'The current note reopens.'),
      { resume: 'picker' }, until('Resume Session (Current Folder)'), until('Violet archive'),
      until('› Leave a note for the picker'), stable(), screen('current-and-legacy'),
      keys('Enter'), until('The current note reopens.'), stable(), screen('resumed-in-second-client'),
    ],
    provider: replies('The current note reopens.'),
    legacy: { id: 'legacy-violet', title: 'Violet archive', prompt: 'Can you find the violet bicycle?' },
  },
  {
    id: 'session-delete',
    titles: ['Discard this session.', 'Keep this session.'],
    steps: [
      ...turn('Discard this session.', 'This conversation will be deleted.'),
      ...command('/close', 'No session attached.'),
      ...command('/new', 'New session started'),
      ...turn('Keep this session.', 'This conversation remains.'),
      ...command('/sessions', 'Resume Session'),
      { text: 'Discard this session' }, until('› Discard this session'), keys('C-d'),
      until('Delete session?'), screen('delete-confirmation'), keys('Enter'),
      until('Session deleted'), stable(), screen('deleted'),
      ...command('/sessions', 'Resume Session'), until('› Keep this session'), screen('kept-session'),
      { text: 'Discard this session.' }, until('No matching sessions.'), screen('deleted-session-absent'),
    ],
    provider: replies('This conversation will be deleted.', 'This conversation remains.'),
  },
];
