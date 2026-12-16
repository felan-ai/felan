import { writeFileSync } from 'node:fs';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');
if (process.platform === 'win32') throw new Error('Record the Unix terminal cases on Unix');

const pi = new URL('../../../original/apps/felan/node_modules/@earendil-works/pi-tui/dist/terminal-image.js', import.meta.url);
const { detectCapabilities, getTerminalColorMode } = await import(pi);
const specs = [
  { name: 'unknown', env: { TERM: 'xterm-256color' } },
  { name: 'true-color-hint', env: { COLORTERM: '24BIT' } },
  { name: 'direct-term', env: { TERM: 'xterm-direct' } },
  { name: 'ghostty-no-colorterm', env: { TERM_PROGRAM: 'ghostty' } },
  { name: 'vscode-no-colorterm', env: { TERM_PROGRAM: 'vscode' } },
  { name: 'iterm2', env: { TERM_PROGRAM: 'iTerm.app' } },
  { name: 'overrides-off', env: { TERM_PROGRAM: 'kitty', PI_HYPERLINKS: '0', PI_TRUE_COLOR: '0', PI_IMAGE_PROTOCOL: 'none' } },
  { name: 'overrides-on', env: { PI_HYPERLINKS: '1', PI_TRUE_COLOR: '1', PI_IMAGE_PROTOCOL: 'kitty' } },
  { name: 'tmux-forwards', env: { TMUX: 'fixture' }, forwards: true },
  { name: 'tmux-strips', env: { TERM: 'tmux-256color', COLORTERM: 'truecolor' }, forwards: false },
  { name: 'tmux-override', env: { TMUX: 'fixture', PI_HYPERLINKS: '1' }, forwards: false },
];
const cases = specs.map(spec => {
  Object.assign(process.env, spec.env);
  let probes = 0;
  try {
    const caps = detectCapabilities(() => {
      probes++;
      return spec.forwards ?? false;
    });
    return { ...spec, expected: { caps, probes, colorMode: getTerminalColorMode(caps) } };
  } finally {
    for (const key of Object.keys(spec.env)) delete process.env[key];
  }
});
const output = process.argv[2] ?? new URL('capabilities.jsonl', import.meta.url);
writeFileSync(output, cases.map(row => JSON.stringify(row)).join('\n') + '\n');
console.log(`Recorded ${cases.length} terminal startup cases`);
