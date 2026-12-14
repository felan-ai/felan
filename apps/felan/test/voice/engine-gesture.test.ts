import { expect, it } from 'vitest';
import type { VoiceKeyAction } from '../../src/voice/contracts.js';
import { holding, initialGesture, keyGesture } from '../../src/voice/engine/gesture.js';

const cases: {
  name: string;
  inCall?: boolean;
  keys: readonly (readonly [VoiceKeyAction, number])[];
  held: readonly boolean[];
  toggles: readonly number[];
  hint?: number;
}[] = [
  { name: 'single short tap', keys: [['down', 0], ['up', 249]], held: [true, false], toggles: [], hint: 400 },
  { name: '250 ms hold', keys: [['down', 0], ['up', 250], ['down', 400]], held: [true, false, true], toggles: [] },
  { name: 'double at the limit', keys: [['down', 0], ['up', 100], ['down', 400], ['up', 420]], held: [true, false, true, false], toggles: [3] },
  { name: 'two separate presses', keys: [['down', 0], ['up', 100], ['down', 401]], held: [true, false, true], toggles: [] },
  { name: 'key repeat', keys: [['down', 0], ['down', 200], ['up', 330]], held: [true, true, false], toggles: [] },
  { name: 'tap latch', keys: [['tap', 0], ['tap', 500]], held: [true, false], toggles: [] },
  { name: 'tap double', keys: [['tap', 0], ['tap', 400]], held: [true, false], toggles: [1] },
  { name: 'tap during a call', inCall: true, keys: [['tap', 0], ['tap', 400]], held: [false, false], toggles: [1] },
  { name: 'two cancelled presses', keys: [['down', 0], ['cancel', 30], ['down', 90], ['cancel', 120]], held: [true, false, true, false], toggles: [] },
  { name: 'cancel during the second press', keys: [['down', 0], ['up', 30], ['down', 90], ['cancel', 120]], held: [true, false, true, false], toggles: [] },
  { name: 'cancel while a tap is pending', keys: [['down', 0], ['up', 30], ['cancel', 50], ['down', 90], ['up', 120]], held: [true, false, false, true, false], toggles: [], hint: 490 },
];

it.each(cases)('recognizes $name', ({ inCall = false, keys, held, toggles, hint }) => {
  let state = initialGesture;
  const actualHeld: boolean[] = [];
  const actualToggles: number[] = [];
  for (const [index, [key, at]] of keys.entries()) {
    const result = keyGesture(state, key, at, inCall);
    state = result.state;
    actualHeld.push(holding(state));
    if (result.toggleCall) actualToggles.push(index);
  }
  expect(actualHeld).toEqual(held);
  expect(actualToggles).toEqual(toggles);
  if (hint !== undefined) expect(state.pending).toEqual({ kind: 'press', until: hint });
  if (keys.at(-1)?.[0] === 'cancel') expect(state.pending).toBeUndefined();
});
