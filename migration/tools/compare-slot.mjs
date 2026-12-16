import { realpathSync } from 'node:fs';
import { join } from 'node:path';

// FELAN_COMPARE_SLOT gives a comparison process fixture roots of its own, so that the verification can run
// comparisons side by side. Unset or empty means slot 0: the default roots and the old behavior, including
// recorders that wait for other comparison runs. A slot from 1 to 9 is owned by one process at a time, which
// the caller guarantees; such a process does not wait for other comparison runs.
export const maxCompareSlot = 9;

export function compareSlot(env = process.env) {
  const value = env.FELAN_COMPARE_SLOT;
  if (value === undefined || value === '') return 0;
  if (!/^[1-9]$/.test(value)) throw new Error(`FELAN_COMPARE_SLOT must be a digit from 1 to ${maxCompareSlot}, not ${JSON.stringify(value)}`);
  return Number(value);
}

function checked(slot) {
  if (!Number.isInteger(slot) || slot < 0 || slot > maxCompareSlot) throw new Error(`No comparison slot ${slot}`);
  return slot;
}

// A slot's roots have the length of the default roots, because a few recorded values depend on the length of the fixture path.
export const sessionFixtureName = (slot = compareSlot()) => checked(slot) === 0 ? 'felan-session-compare-m1' : `felan-session-compare-s${slot}`;

const tuiPairs = ['ab', 'cd', 'ef', 'gh', 'ij', 'kl', 'mn', 'op', 'qr', 'st'];
export const tuiFixtureNames = (slot = compareSlot()) => [...tuiPairs[checked(slot)]].map(side => `felan-tui-compare-${side}`);

export const slotRoots = (slot = compareSlot()) => {
  const tmp = realpathSync('/tmp');
  return [sessionFixtureName(slot), ...tuiFixtureNames(slot)].map(name => join(tmp, name));
};
