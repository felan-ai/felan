export interface SessionClock {
  now(): number;
  /** Runs the callback once after the delay and returns a function that cancels it. */
  setTimeout(callback: () => void, delayMs: number): () => void;
}

export interface SessionRetryOptions {
  baseMs?: number;
  capMs?: number;
  random?: () => number;
}

export const systemClock: SessionClock = {
  now: () => Date.now(),
  setTimeout(callback, delayMs) {
    const timer = setTimeout(callback, delayMs);
    return () => clearTimeout(timer);
  },
};

export function retryDelay(attempt: number, options: SessionRetryOptions): number {
  const ceiling = Math.min(options.capMs ?? 60_000, (options.baseMs ?? 1_000) * 2 ** Math.min(attempt, 30));
  const random = Math.min(1, Math.max(0, (options.random ?? Math.random)()));
  return Math.max(1, Math.ceil(ceiling * (0.5 + random * 0.5)));
}
