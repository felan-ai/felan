import { deflateRawSync, inflateRawSync } from 'node:zlib';

export const tag = (kind, ...data) => ({ $felan: [kind, ...data] });
const pack = bytes => deflateRawSync(bytes).toString('base64');
const unpack = text => inflateRawSync(Buffer.from(text, 'base64'));

export function encode(value, ancestors = []) {
  if (value === undefined) return tag('undefined');
  if (typeof value === 'string') {
    if (value.length >= 512) {
      const unit = String.fromCodePoint(value.codePointAt(0));
      const count = value.length / unit.length;
      if (Number.isInteger(count) && unit.repeat(count) === value) return tag('repeat', encode(unit), count);
      return tag('deflate-utf16le', pack(Buffer.from(value, 'utf16le')));
    }
    return value.isWellFormed() ? value : tag('utf16le', Buffer.from(value, 'utf16le').toString('base64'));
  }
  if (typeof value === 'number' && (!Number.isFinite(value) || Object.is(value, -0))) return tag('number', Object.is(value, -0) ? '-0' : String(value));
  if (typeof value === 'bigint') return tag('bigint', String(value));
  if (typeof value === 'function') return tag('function');
  if (value === null || typeof value !== 'object') return value;
  if (value instanceof Uint8Array) return value.length < 4096 ? tag('bytes', Buffer.from(value).toString('base64')) : tag('deflate-bytes', pack(value));
  if (value instanceof Date) return tag('date', value.getTime());
  const at = ancestors.indexOf(value);
  if (at >= 0) return tag('ancestor', ancestors.length - at);
  const chain = [...ancestors, value];
  if (Array.isArray(value)) {
    const data = Array.from(value, (v, i) => Object.hasOwn(value, i) ? encode(v, chain) : tag('hole'));
    if (data.length >= 32) {
      const json = JSON.stringify(data);
      if (json.length > 4096) return tag('deflate-array', pack(Buffer.from(json)));
    }
    return data;
  }
  const entries = [];
  const proto = Object.getPrototypeOf(value);
  let special = proto !== Object.prototype || Object.hasOwn(value, '$felan');
  for (const key of Object.getOwnPropertyNames(value)) {
    const d = Object.getOwnPropertyDescriptor(value, key);
    special ||= key.length >= 512 || !key.isWellFormed() || !d.enumerable || !('value' in d);
    const field = !('value' in d) ? tag('getter') : key === 'toJSON' && typeof d.value === 'function' && !d.enumerable ? tag('key-hook') : encode(d.value, chain);
    entries.push([encode(key), field, d.enumerable]);
  }
  if (special) return tag('object', proto === Object.prototype ? 'plain' : proto === null ? null : encode(proto), entries);
  return Object.fromEntries(entries.map(([key, field]) => [key, field]));
}

export function decode(value, ancestors = []) {
  if (value === null || typeof value !== 'object') return value;
  if (Array.isArray(value)) {
    const array = new Array(value.length);
    for (const [i, child] of value.entries()) if (child?.$felan?.[0] !== 'hole') array[i] = decode(child, [...ancestors, array]);
    return array;
  }
  if (Object.hasOwn(value, '$felan')) {
    const [kind, a, b] = value.$felan;
    switch (kind) {
      case 'undefined': return undefined;
      case 'repeat': return decode(a).repeat(b);
      case 'utf16le': return Buffer.from(a, 'base64').toString('utf16le');
      case 'deflate-utf16le': return unpack(a).toString('utf16le');
      case 'number': return Number(a);
      case 'bigint': return BigInt(a);
      case 'date': return new Date(a);
      case 'function': return () => {};
      case 'bytes': return Uint8Array.from(Buffer.from(a, 'base64'));
      case 'deflate-bytes': return Uint8Array.from(unpack(a));
      case 'deflate-array': return decode(JSON.parse(unpack(a)), ancestors);
      case 'ancestor': return ancestors.at(-a);
      case 'object': {
        const object = Object.create(a === 'plain' ? Object.prototype : decode(a));
        for (const [key, v, enumerable] of b) {
          const desc = v?.$felan?.[0] === 'getter' ? { get() { throw new Error('Unexpected getter read'); } } : {
            value: v?.$felan?.[0] === 'key-hook' ? key => ({ key }) : decode(v, [...ancestors, object]), writable: true,
          };
          Object.defineProperty(object, decode(key), { ...desc, enumerable, configurable: true });
        }
        return object;
      }
      default: throw new Error(`Unknown value encoding: ${kind}`);
    }
  }
  const object = {};
  for (const [key, v] of Object.entries(value)) Object.defineProperty(object, key, {
    value: decode(v, [...ancestors, object]), enumerable: true, configurable: true, writable: true,
  });
  return object;
}
