export function reportDaemonTiming(label: string, event: string, duration: number | undefined, detail?: string): void;

export function daemonProcessTiming(label: string, options?: { reportStart?: boolean }): {
  mark(phase: string, detail?: string): void;
  finishStart(phase?: string, detail?: string): void;
  finishStop(): void;
  firstOutput(stream: string): void;
  stopRequest(method: string): void;
  stopAck(detail?: string): void;
  stopped(phase: string, detail?: string): void;
  exit(code: number | null, signal: string | null): void;
};

export function daemonTestTiming(label: string, name: string, runTest: () => Promise<void>): Promise<void>;
