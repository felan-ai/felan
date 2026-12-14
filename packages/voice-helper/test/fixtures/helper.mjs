import { createInterface } from 'node:readline';

const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
const mode = process.env.FELAN_TEST_HELPER_MODE;
const write = (event) => process.stdout.write(`${JSON.stringify(event)}\r\n`);
const state = (state) => write({ type: 'state', state });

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
