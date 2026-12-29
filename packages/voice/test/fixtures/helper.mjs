import { writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline';

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
const mode = process.env.FELAN_TEST_HELPER_MODE;
const write = (event) => process.stdout.write(`${JSON.stringify(event)}\r\n`);
const state = (state) => write({ type: 'state', state });

if (process.argv[2] === 'keys') {
  runKeys();
} else {
  runCall();
}

function runKeys() {
  if (mode === 'before-ready') write({ type: 'listening' });
  if (mode !== 'no-ready') write({ type: 'ready', version: mode === 'version' ? 2 : 1 });
  if (mode === 'stuck') {
    setInterval(() => {}, 1_000);
    write({ type: 'unavailable', reason: 'failed', message: String(process.pid) });
  }
  input.on('line', (line) => {
    const command = JSON.parse(line);
    if (command.type === 'shutdown' && mode !== 'stuck') {
      if (process.env.FELAN_TEST_SHUTDOWN_PATH) writeFileSync(process.env.FELAN_TEST_SHUTDOWN_PATH, line);
      process.exit(0);
    }
    if (command.type !== 'arm' || typeof command.armed !== 'boolean') return;
    if (mode === 'exit') process.exit(3);
    if (mode === 'oversized') process.stdout.write(' '.repeat(512 * 1024 + 1));
    else if (mode === 'utf8') process.stdout.write(Buffer.from([0xff, 0x0a]));
    else if (mode === 'unknown') write({ type: 'playback', active: true });
    else if (mode === 'extra') write({ type: 'listening', extra: true });
    else if (mode === 'bad-key') write({ type: 'key', action: 'tap' });
    else if (mode === 'bad-reason') write({ type: 'unavailable', reason: 'missing', message: 'Not available' });
    else if (mode === 'bad-message') write({ type: 'unavailable', reason: 'permission', message: false });
    else if (mode === 'duplicate-ready') write({ type: 'ready', version: 1 });
    else if (command.armed) {
      write({ type: 'unavailable', reason: 'permission', message: 'Allow Accessibility' });
      write({ type: 'listening' });
      write({ type: 'key', action: 'down' });
      write({ type: 'key', action: 'cancel' });
    } else {
      write({ type: 'key', action: 'up' });
    }
  });
}

function runCall() {
  console.error(`helper pid ${process.pid}`);
  write({ type: 'ready', version: mode === 'version' ? 2 : 1 });
  if (mode === 'stuck') setInterval(() => {}, 1_000);

  input.on('close', () => { if (mode !== 'stuck') process.exit(0); });
  input.on('line', (line) => {
    const command = JSON.parse(line);
    switch (command.type) {
      case 'list_devices':
        if (mode === 'stuck') break;
        if (mode === 'oversized') {
          process.stdout.write(' '.repeat(512 * 1024 + 1));
        } else if (mode === 'unknown') {
          write({ type: 'devices', inputs: [], outputs: [], extra: 'unexpected' });
        } else {
          write({
            type: 'devices',
            inputs: [{ id: 'm', name: 'Microphone 🎙', is_default: true }],
            outputs: [{ id: 's', name: 'Speaker', is_default: false }],
          });
        }
        break;
      case 'start':
        if (mode === 'error') {
          write({ type: 'error', message: 'Cannot open microphone' });
        } else {
          state('connecting');
          write({ type: 'offer', sdp: `offer ${command.microphone ?? ''} ${command.speaker ?? ''} ${command.input_muted ?? false}` });
        }
        break;
      case 'apply_answer':
        if (command.sdp === 'exit') process.exit(3);
        if (command.sdp === 'wait') state('disconnected');
        if (command.sdp === 'failed' || command.sdp === 'closed') state(command.sdp);
        if (command.sdp === 'answer') state('connected');
        break;
      case 'send_data':
        write({ type: 'data', message: JSON.stringify({ replyTo: JSON.parse(command.message) }) });
        break;
      case 'set_input_muted':
        write({ type: 'data', message: JSON.stringify({ muted: command.muted }) });
        break;
      case 'set_speaker_suppressed':
        write({ type: 'playback', active: !command.suppressed });
        write({ type: 'level', input: 0.25, output: command.suppressed ? 0 : 1 });
        break;
      case 'stop':
        state('closed');
        write({ type: 'stopped' });
        break;
      case 'shutdown':
        if (mode !== 'stuck') process.exit(0);
        break;
    }
  });
}
