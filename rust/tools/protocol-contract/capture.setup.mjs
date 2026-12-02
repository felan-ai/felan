import { writeFileSync } from 'node:fs';
import { basename } from 'node:path';
import { afterAll, expect, vi } from 'vitest';
import { encode } from './values.mjs';
import { errorFields, registerSchema, resultValue } from './reference.mjs';

vi.useFakeTimers({ toFake: ['Date'], now: 0 });
const file = basename(expect.getState().testPath);
const deferred = [];
const decoders = [];
const rows = new Set();
const local = {};
let captureError;
function call(fn, args, invoke) {
  let value, error, threw = false;
  try { value = invoke(); } catch (e) { error = e; threw = true; }
  const save = () => {
    const inputs = args.map((a, i) => fn === 'parseSchema' && i === 0 ? registerSchema(a, local) : encode(a));
    const expect = threw ? { ok: false, error: errorFields(error) } : { ok: true, value: resultValue(fn, value) };
    rows.add(JSON.stringify({ fn, args: inputs, expect }));
  };
  // The benchmark replaces its prefix rather than mutating it. Keep recording I/O outside its timed loop.
  if (file.endsWith('.perf.test.ts')) deferred.push(save);
  else { try { save(); } catch (e) { captureError = e; } }
  if (threw) throw error;
  return value;
}

globalThis.protocolCapture = { wrap(fn, target) {
  if (fn === 'JsonLineDecoder') return class extends target {
    constructor(...args) { super(...args); this.record = { fn, args: [], expect: { ok: true, value: [] } }; decoders.push(this.record); }
    step(method, args, invoke) {
      this.record.args.push([method, ...args.map(a => encode(a))]);
      let value;
      try { value = invoke(); } catch (error) { this.record.expect.value.push({ ok: false, error: errorFields(error) }); throw error; }
      this.record.expect.value.push({ ok: true, value: encode(value) });
      return value;
    }
    push(...args) { return this.step('push', args, () => super.push(...args)); }
    finish(...args) { return this.step('finish', args, () => super.finish(...args)); }
  };
  return new Proxy(target, {
    apply(fnTarget, self, args) { return call(fn, args, () => Reflect.apply(fnTarget, self, args)); },
    construct(fnTarget, args) { return call(fn, args, () => Reflect.construct(fnTarget, args)); },
  });
} };

afterAll(() => {
  if (captureError) throw captureError;
  for (const save of deferred) save();
  for (const row of decoders) rows.add(JSON.stringify(row));
  writeFileSync(`${process.env.FELAN_PROTOCOL_CAPTURE}/${file}.jsonl`, [...rows].join('\n') + '\n');
  writeFileSync(`${process.env.FELAN_PROTOCOL_CAPTURE}/${file}.schemas`, JSON.stringify(local));
  vi.useRealTimers();
});
