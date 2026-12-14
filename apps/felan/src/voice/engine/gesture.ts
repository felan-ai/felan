import type { VoiceKeyAction } from '../contracts.js';

const HOLD_MS = 250;
const DOUBLE_MS = 400;

export interface VoiceGesture {
  readonly press?: { readonly at: number; readonly intercepted?: boolean; readonly double?: boolean };
  readonly pending?: { readonly kind: 'press' | 'tap'; readonly until: number };
  readonly latched: boolean;
}

export const initialGesture: VoiceGesture = { latched: false };

export function holding(gesture: VoiceGesture): boolean {
  return gesture.latched || (gesture.press !== undefined && !gesture.press.intercepted);
}

export function resetGesture(gesture: VoiceGesture): VoiceGesture {
  return gesture.press ? { latched: false, press: { ...gesture.press, intercepted: true } } : initialGesture;
}

export function keyGesture(state: VoiceGesture, action: VoiceKeyAction, now: number, inCall: boolean): {
  state: VoiceGesture;
  interrupt?: boolean;
  toggleCall?: boolean;
} {
  if (action === 'cancel') {
    return { state: state.press || state.pending ? { latched: state.latched } : state };
  }
  if (action === 'up') {
    if (!state.press) return { state };
    const { at, intercepted, double } = state.press;
    if (intercepted || now - at >= HOLD_MS) return { state: { latched: state.latched } };
    if (double) return { state: initialGesture, toggleCall: true };
    return { state: { latched: state.latched, pending: { kind: 'press', until: at + DOUBLE_MS } } };
  }
  if (state.press) return { state };
  const pending = state.pending;
  const double = pending !== undefined && now <= pending.until && pending.kind === (action === 'down' ? 'press' : 'tap');
  if (action === 'down') {
    return {
      state: { latched: state.latched, press: { at: now, double } },
      interrupt: true,
    };
  }
  if (double) return { state: initialGesture, toggleCall: true, interrupt: true };
  return {
    state: { latched: !inCall && !state.latched, pending: { kind: 'tap', until: now + DOUBLE_MS } },
    interrupt: inCall || !state.latched,
  };
}
