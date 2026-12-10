import { createConnection } from 'node:net';

process.on('message', id => {
  const socket = createConnection(process.argv[2]);
  const failed = () => process.send({ id, connected: false });
  socket.once('error', failed);
  socket.once('connect', () => {
    socket.removeListener('error', failed);
    process.send({ id, connected: true }, socket, () => socket.destroy());
  });
});
