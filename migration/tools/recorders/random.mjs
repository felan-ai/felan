import crypto from 'node:crypto';
import { syncBuiltinESMExports } from 'node:module';

export function fixtureRandom(label) {
  let counter = 0;
  const bytes = length => {
    const blocks = [];
    for (let size = 0; size < length; size += 32) blocks.push(crypto.createHash('sha256').update(`${label}:${counter++}`).digest());
    return Buffer.concat(blocks).subarray(0, length);
  };
  crypto.randomUUID = () => {
    const value = bytes(16);
    value[6] = (value[6] & 15) | 64;
    value[8] = (value[8] & 63) | 128;
    const hex = value.toString('hex');
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  };
  Object.defineProperty(globalThis.crypto, 'getRandomValues', {
    configurable: true, writable: true,
    value(target) {
      new Uint8Array(target.buffer, target.byteOffset, target.byteLength).set(bytes(target.byteLength));
      return target;
    },
  });
  syncBuiltinESMExports();
  return bytes;
}
