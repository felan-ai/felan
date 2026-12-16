import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4.');
const root = fileURLToPath(new URL('../../../', import.meta.url));
const isolated = await mkdtemp(resolve(tmpdir(), 'felan-voice-input-'));
const previous = { ...process.env };
const previousDirectory = process.cwd();
try {
  const home = resolve(isolated, 'home');
  const agentDir = resolve(isolated, 'agent');
  const bin = resolve(isolated, 'bin');
  for (const directory of [home, agentDir, bin, resolve(isolated, 'runtime'), resolve(isolated, 'tmp')]) {
    await mkdir(directory);
  }
  for (const program of ['claude', 'agy']) {
    await writeFile(resolve(bin, program), '#!/bin/sh\nexit 97\n', { mode: 0o700 });
  }
  for (const name of Object.keys(process.env)) delete process.env[name];
  process.env.HOME = home;
  process.env.FELAN_AGENT_DIR = agentDir;
  process.env.TMPDIR = resolve(isolated, 'tmp');
  process.env.XDG_CONFIG_HOME = resolve(home, '.config');
  process.env.FELAN_DEPENDENCY_INSTALLS = 'deny';
  process.env.PATH = bin;
  process.env.TERM = 'xterm-256color';
  process.env.COLORTERM = 'truecolor';
  process.env.COLORFGBG = '0;0';
  process.chdir(isolated);
  await mkdir(resolve(agentDir, 'tui'));
  await writeFile(resolve(agentDir, 'tui/settings.json'), '{"theme":"felan-dark"}\n');

  const require = createRequire(new URL('../../../original/apps/felan/package.json', import.meta.url));
  const { TuiAltScreen, setKittyProtocolActive } = await import(pathToFileURL(require.resolve('@earendil-works/pi-tui')));
  const { runVoiceTerminal } = await import(new URL('../../../original/apps/felan/dist/voice/terminal/index.js', import.meta.url));
  const ready = {
    phase: 'off', mode: 'idle', micMuted: true,
    settings: { provider: 'openai-codex', model: 'gpt-live-1.1-codex', key: 'f8', updates: 'immediate' },
    sessions: [], captions: [],
  };
  const input = data => ({ input: data });
  const update = change => ({ update: change });
  const abort = { abort: true };
  const key = value => ({ settings: { ...ready.settings, key: value } });
  const cases = [];
  const add = (group, name, kitty, initial, steps) => cases.push({ group, name, kitty, initial: { ...ready, ...initial }, steps });

  add('kitty', 'kitty modified press, repeat, unrelated release and changed setting', true, key('ctrl+f8'), [
    input('\x1b[19;5:1~'), input('\x1b[19;5:2~'), input('\x1b[20;5:3~'),
    update({ phase: 'speaking', mode: 'call', ...key('f9') }), input('\x1b[19;1:3~'), abort,
  ]);
  for (const [binding, modifier] of [['f8', 1], ['shift+f8', 2], ['alt+f8', 3], ['ctrl+f8', 5], ['super+f8', 9], ['ctrl+shift+f8', 6]]) {
    add('kitty', `kitty ${binding} press and modifier-free release`, true, key(binding), [
      input(`\x1b[19;${modifier}:1~`), input(`\x1b[19;${modifier}:2~`), input('\x1b[19;1:3~'), input('q'),
    ]);
  }
  add('kitty', 'held key ignores duplicate presses and unrelated keys', true, {}, [
    input('\x1b[19;1:1~'), input('\x1b[19;1:1~'), input('\x1b[20;1:1~'),
    input('\x1b[20;1:3~'), input('\x1b[19;1:3~'), input('\x1b[19;1:3~'), input('q'),
  ]);
  add('kitty', 'orphan releases and repeats do not start a hold', true, {}, [
    input('\x1b[19;1:3~'), input('\x1b[19;1:2~'), input('\x1b[19;1:1~'), input('\x1b[19;5:3~'), input('q'),
  ]);
  add('kitty', 'multiple hold and release cycles', true, {}, [
    input('\x1b[19;1:1~'), input('\x1b[19;1:3~'), input('\x1b[19;1:1~'), input('\x1b[19;1:3~'), input('q'),
  ]);
  add('settings', 'old held identity survives a setting change before the new key works', true, key('ctrl+f8'), [
    input('\x1b[19;5:1~'), update(key('f9')), input('\x1b[20;1:1~'), input('\x1b[20;1:3~'),
    input('\x1b[19;1:3~'), input('\x1b[20;1:1~'), input('\x1b[20;1:3~'), input('q'),
  ]);
  add('settings', 'changing to right-option still releases the old terminal hold', true, {}, [
    input('\x1b[19;1:1~'), update(key('right-option')), input('\x1b[19;1:3~'), input('\x1b[19;1:1~'), input('q'),
  ]);
  add('legacy', 'legacy F8 tap ignores reported repeat and release', false, {}, [
    input('\x1b[19~'), input('\x1b[19;1:2~'), input('\x1b[19;1:3~'), input('q'),
  ]);
  add('legacy', 'legacy modified key taps on every press without holding', false, key('ctrl+f8'), [
    input('\x1b[19~'), input('\x1b[19;5~'), input('\x1b[19;5~'), input('\x1b[19;5:2~'), input('\x1b[19;5:3~'), input('q'),
  ]);
  for (const [label, data] of [['q', 'q'], ['escape', '\x1b'], ['ctrl-c', '\x03']]) {
    add('quit', `${label} exits a call without closing the engine`, false, { phase: 'listening', mode: 'call' }, [input(data)]);
    add('cleanup', `${label} releases the held key before terminal stop`, true, {}, [input('\x1b[19;1:1~'), input(data)]);
  }
  add('cleanup', 'abort releases the held key before terminal stop', true, {}, [input('\x1b[19;1:1~'), abort]);
  add('cleanup', 'input after quit in the same turn has no effect', true, {}, [
    input('\x1b[19;1:1~'), input('q'), input('\x1b[19;1:3~'), input('\x1b[19;1:1~'), input('\x1b[O'), input('\x1b[I'),
  ]);
  for (const kitty of [false, true]) {
    add('right-option', `right-option ignores terminal keys with kitty ${kitty}`, kitty, key('right-option'), [
      input('\x1b[19~'), input('é'), input('\x1b[19;1:1~'), input('\x1b[19;1:2~'), input('\x1b[19;1:3~'), input('q'),
    ]);
    add('focus', `focus reports do not reach the right-option view with kitty ${kitty}`, kitty, key('right-option'), [
      input('\x1b[O'), input('\x1b[I'), input('\x1b[19~'), input('é'), abort,
    ]);
  }
  add('focus', 'focus changes leave a held microphone key held', true, {}, [
    input('\x1b[19;1:1~'), input('\x1b[O'), input('\x1b[I'), input('\x1b[19;1:3~'), input('q'),
  ]);
  add('focus', 'duplicate focus reports remain duplicate engine commands', true, {}, [
    input('\x1b[I'), input('\x1b[I'), input('\x1b[O'), input('\x1b[O'), input('q'),
  ]);

  const records = [];
  for (const scenario of cases) {
    let status = structuredClone(scenario.initial);
    const commands = [];
    const lifecycle = [];
    const listeners = new Set();
    const delivered = [];
    let closeCalls = 0;
    let startCalls = 0;
    let stopCalls = 0;
    let tui;
    const originalSetFocus = TuiAltScreen.prototype.setFocus;
    TuiAltScreen.prototype.setFocus = function (component) {
      tui = this;
      const handleInput = component.handleInput;
      component.handleInput = function (data) {
        delivered.push(data);
        return handleInput.call(this, data);
      };
      return originalSetFocus.call(this, component);
    };
    const terminal = {
      columns: 100, rows: 24, kittyProtocolActive: scenario.kitty, written: [], input() {},
      start(onInput) { this.input = onInput; setKittyProtocolActive(this.kittyProtocolActive); },
      stop() { stopCalls++; lifecycle.push({ stop: true }); },
      async drainInput() {},
      write(data) { this.written.push(data); },
      moveBy() {}, hideCursor() {}, showCursor() {}, clearLine() {}, clearFromCursor() {}, clearScreen() {},
      setTitle() {}, setProgress() {}, setProgramStatus() {},
    };
    const engine = {
      status: () => status,
      dispatch(command) { commands.push(structuredClone(command)); lifecycle.push({ command: structuredClone(command) }); },
      async close() { closeCalls++; },
      onStatus(listener) { listeners.add(listener); return () => listeners.delete(listener); },
    };
    const controller = new AbortController();
    const started = Promise.withResolvers();
    const running = runVoiceTerminal(engine, controller.signal, () => { startCalls++; started.resolve(); }, { agentDir, terminal });
    try {
      await Promise.race([started.promise, running.then(() => { throw new Error('Voice terminal stopped before start.'); })]);
      terminal.input('\x1b[?1;2c');
      await Promise.resolve();
      await Promise.resolve();
      tui.renderNow(true);
      const initialCommands = structuredClone(commands);
      const steps = [];
      for (const step of scenario.steps) {
        const commandStart = commands.length;
        const deliveredStart = delivered.length;
        if ('input' in step) terminal.input(step.input);
        if ('update' in step) {
          status = { ...status, ...structuredClone(step.update) };
          for (const listener of listeners) listener(status);
          tui.renderNow(true);
        }
        if (step.abort) controller.abort();
        steps.push({ ...step, expected: structuredClone(commands.slice(commandStart)), delivered: delivered.slice(deliveredStart) });
      }
      const cleanupStart = commands.length;
      await running;
      assert.equal(startCalls, 1, scenario.name);
      assert.equal(stopCalls, 1, scenario.name);
      assert.equal(closeCalls, 0, scenario.name);
      assert.equal(listeners.size, 0, scenario.name);
      records.push({ group: scenario.group, name: scenario.name, kitty: scenario.kitty, initial: scenario.initial,
        initialCommands, steps, cleanup: structuredClone(commands.slice(cleanupStart)), expected: commands,
        writes: terminal.written, lifecycle, startCalls, stopCalls, closeCalls, remainingListeners: listeners.size });
    } finally {
      controller.abort();
      await running;
      TuiAltScreen.prototype.setFocus = originalSetFocus;
      setKittyProtocolActive(false);
    }
  }
  const output = resolve(root, 'crates/felan-tui/tests/voice-input-cases.json');
  if (process.argv.includes('--check')) {
    assert.deepEqual(records, JSON.parse(await readFile(output, 'utf8')));
    console.log(`Checked ${records.length} original voice input cases against ${output}`);
  } else {
    await writeFile(output, JSON.stringify(records) + '\n');
    console.log(`Recorded ${records.length} original voice input cases in ${output}`);
  }
  for (const group of [...new Set(records.map(record => record.group))]) {
    console.log(`${group}: ${records.filter(record => record.group === group).length}`);
  }
} finally {
  process.chdir(previousDirectory);
  for (const name of Object.keys(process.env)) if (!(name in previous)) delete process.env[name];
  Object.assign(process.env, previous);
  await rm(isolated, { recursive: true, force: true });
}
