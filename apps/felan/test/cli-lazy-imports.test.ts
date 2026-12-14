import { beforeEach, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  configImports: 0,
  updateImports: 0,
  voiceImports: 0,
  configOptions: vi.fn(async () => [{ name: 'test-fast', extensionId: 'codex', field: 'fast',
    configField: { type: 'boolean', description: 'Fast execution' } }]),
  parseValue: vi.fn((_option: unknown, value: string | boolean) => value),
  update: vi.fn(async () => 7),
  updateCheck: vi.fn(async () => 5),
  voice: vi.fn(async () => 6),
}));

vi.mock('../src/cli-config.js', () => {
  state.configImports += 1;
  return { cliConfigOptions: state.configOptions, parseCliConfigValue: state.parseValue };
});
vi.mock('../src/update.js', () => {
  state.updateImports += 1;
  return { runFelanUpdate: state.update, runFelanUpdateCheck: state.updateCheck };
});
vi.mock('../src/voice/main.js', () => {
  state.voiceImports += 1;
  return { runVoice: state.voice };
});

beforeEach(() => {
  vi.resetModules(); vi.clearAllMocks();
  state.configImports = 0; state.updateImports = 0; state.voiceImports = 0;
});

it('imports voice only to launch the voice command, not to check help or usage', async () => {
  const { runCli } = await import('../src/cli-main.js');
  const writeOutput = vi.fn(); const writeError = vi.fn();
  expect(await runCli(['voice', '--help'], { writeOutput })).toBe(0);
  expect(await runCli(['voice', '--focus'], { writeError })).toBe(1);
  expect(state.voiceImports).toBe(0);
  expect(await runCli(['voice', '--call', '--background', '--focus', 'session'], { writeError })).toBe(6);
  expect(state.voiceImports).toBe(1);
  expect(state.voice).toHaveBeenCalledExactlyOnceWith({ background: true, call: true, focus: 'session', writeError });
  expect(state.configImports).toBe(0);
});

it('launches ordinary arguments without importing extension definitions or the updater', async () => {
  const { runCli } = await import('../src/cli-main.js');
  const launch = vi.fn(async () => {});
  expect(await runCli(['--session', 'existing', '--verbose', '--', '--test-fast'], { launch })).toBe(0);
  expect(launch).toHaveBeenCalledWith({ continueRecent: false, verbose: true, sessionId: 'existing',
    restartArgs: ['--verbose'], initialMessage: '--test-fast' });
  expect(state.configImports).toBe(0); expect(state.updateImports).toBe(0);
});

it('prints the version and rejects invalid built-in values without loading extension definitions', async () => {
  const { runCli } = await import('../src/cli-main.js');
  const writeOutput = vi.fn(); const writeError = vi.fn();
  expect(await runCli(['--version'], { writeOutput })).toBe(0);
  expect(writeOutput).toHaveBeenCalledOnce();
  expect(await runCli(['--mode', 'invalid'], { writeError })).toBe(1);
  expect(writeError).toHaveBeenCalledWith('--mode requires text or json');
  expect(state.configImports).toBe(0); expect(state.updateImports).toBe(0);
});

it('loads definitions once for extension flags and retains their restart arguments', async () => {
  const { runCli } = await import('../src/cli-main.js');
  const launch = vi.fn(async () => {});
  expect(await runCli(['--test-fast', '--no-test-fast'], { launch })).toBe(0);
  expect(state.configImports).toBe(1); expect(state.configOptions).toHaveBeenCalledOnce();
  expect(state.parseValue).toHaveBeenCalledOnce();
  expect(launch).toHaveBeenCalledWith({ continueRecent: false, verbose: false,
    restartArgs: ['--test-fast', '--no-test-fast'], config: { extensionConfig: { codex: { fast: false } } } });
});

it.each(['--unknown', '--no-unknown'])('loads extension definitions before rejecting %s', async argument => {
  const { runCli } = await import('../src/cli-main.js');
  const writeError = vi.fn();
  expect(await runCli([argument], { writeError })).toBe(1);
  expect(state.configOptions).toHaveBeenCalledOnce();
  expect(writeError).toHaveBeenCalledWith(`Unknown option: ${argument}`);
});

it('includes extension flags in help', async () => {
  const { runCli } = await import('../src/cli-main.js');
  const writeOutput = vi.fn();
  expect(await runCli(['--help'], { writeOutput })).toBe(0);
  expect(state.configOptions).toHaveBeenCalledOnce();
  expect(writeOutput).toHaveBeenCalledWith(expect.stringContaining('--test-fast  Fast execution'));
});

it('imports the updater only for an uninjected update command', async () => {
  const { runCli } = await import('../src/cli-main.js');
  expect(await runCli(['update'], { update: async () => 3 })).toBe(3);
  expect(state.updateImports).toBe(0);
  expect(await runCli(['update'], {})).toBe(7);
  expect(state.updateImports).toBe(1); expect(state.update).toHaveBeenCalledOnce();
  expect(state.configImports).toBe(0);
});

it.each([
  [['--check'], false], [['--check', '--json'], true], [['--json', '--check'], true],
] as const)('routes update %j to the release check without installing', async (options, json) => {
  const { runCli } = await import('../src/cli-main.js');
  const update = vi.fn(async () => 3); const writeOutput = vi.fn(); const writeError = vi.fn();
  expect(await runCli(['update', ...options], { update, writeOutput, writeError })).toBe(5);
  expect(state.updateCheck).toHaveBeenCalledExactlyOnceWith({ json, writeOutput, writeError });
  expect(update).not.toHaveBeenCalled(); expect(state.update).not.toHaveBeenCalled();
});

it.each([['--json'], ['--check', '--check'], ['--check', '--yes'], ['now']])('rejects update %j with usage', async (...options) => {
  const { runCli } = await import('../src/cli-main.js');
  const writeError = vi.fn();
  expect(await runCli(['update', ...options], { update: async () => 3, writeError })).toBe(1);
  expect(writeError).toHaveBeenCalledExactlyOnceWith('Usage: felan update [--check [--json]]');
  expect(state.update).not.toHaveBeenCalled(); expect(state.updateCheck).not.toHaveBeenCalled();
});
