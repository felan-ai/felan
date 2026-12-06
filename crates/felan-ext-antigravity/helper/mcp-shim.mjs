import { createConnection } from 'node:net';

const socket = createConnection({ path: process.argv[2] });
function close() {
  process.stdin.destroy();
  socket.destroy();
}
function fail() {
  process.exitCode = 1;
  close();
}

process.stdin.on('end', close).on('close', close).on('error', fail);
process.stdout.on('close', close).on('error', fail);
socket.on('end', close).on('close', close).on('error', fail);
socket.on('connect', () => process.stdin.pipe(socket));
socket.pipe(process.stdout, { end: false });
