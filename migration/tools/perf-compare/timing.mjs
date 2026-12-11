import assert from 'node:assert/strict';
import { burstSize } from './provider.mjs';
import { statistics } from './report.mjs';

export function pacedTiming(provider, clients, deltas) {
  const { writes, pauses, yieldMs, writeFalse, blockedAtPauseEnd, drainMs } = provider;
  const firstWrite = writes[0].at, lastWrite = writes.at(-1).at;
  assert.equal(writes[0].end, 1);
  assert.equal(writes.at(-1).end, deltas);
  assert.equal(pauses.length, Math.floor((deltas - 1) / burstSize));
  assert(clients.length > 0);
  const delays = clients.flatMap(({ frames }) => {
    let index = 0;
    return writes.map(({ end, at }) => {
      while (frames[index] && frames[index].end < end) index++;
      assert(frames[index], `Client did not receive delta ${end}`);
      const delay = frames[index].at - at;
      assert(delay >= 0, `Client received delta ${end} before provider wrote it`);
      return delay;
    });
  });
  const firstText = Math.min(...clients.map(({ frames }) => frames[0].at));
  const lastText = Math.max(...clients.map(({ frames }) => frames.at(-1).at));
  const ms = (value) => ({ value, unit: 'ms' });
  const count = (value) => ({ value, unit: 'count' });
  const pause = pauses.length ? statistics(pauses) : undefined;
  const wire = statistics(delays);
  return {
    raw: { provider, clients },
    metrics: {
      'provider-span': ms(lastWrite - firstWrite),
      'pause-total': ms(pauses.reduce((sum, value) => sum + value, 0)),
      ...(pause && { 'pause-median': ms(pause.median), 'pause-p95': ms(pause.p95), 'pause-max': ms(pause.max) }),
      'yield-total': ms(yieldMs),
      'first-write-to-first-text': ms(firstText - firstWrite),
      'last-write-to-last-text': ms(lastText - lastWrite),
      'text-receipt-span': ms(lastText - firstText),
      'last-write-to-last-frame': ms(Math.max(...clients.map(({ end }) => end)) - lastWrite),
      'write-to-text-median': ms(wire.median),
      'write-to-text-p95': ms(wire.p95),
      'write-false': count(writeFalse),
      'blocked-at-pause-end': count(blockedAtPauseEnd),
      'drain-total': ms(drainMs),
    },
  };
}
