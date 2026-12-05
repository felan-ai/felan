import { spawn } from 'node:child_process';
import type { ChildProcessWithoutNullStreams } from 'node:child_process';
import type { AgyEvent, AgyProcessOptions, StartAgy } from './contracts.js';

const MAX_LINE_BYTES = 16 * 1024 * 1024;
const MAX_STDERR_BYTES = 8 * 1024;
const KILL_DELAY_MS = 2_000;
const liveGroups = new Set<number>();
let exitListenerInstalled = false;

/** @internal */
export function agyArguments(
  options: Pick<AgyProcessOptions, 'model' | 'agent' | 'settingsJson' | 'conversationId'>,
): string[] {
  const args = [
    '--input-format', 'stream-json',
    '--output-format', 'stream-json',
    '--disable-slash-commands',
    '--model', options.model,
    '--agent', options.agent,
    '--settings', options.settingsJson,
  ];
  if (options.conversationId !== undefined) args.push('--conversation', options.conversationId);
  return args;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function hasOptionalStrings(record: Record<string, unknown>, ...keys: string[]): boolean {
  return keys.every(key => record[key] === undefined || typeof record[key] === 'string');
}

function hasValidUsage(usage: unknown): boolean {
  return usage === undefined || (isRecord(usage) && [
    'input_tokens', 'output_tokens', 'thinking_tokens', 'cache_read_tokens', 'total_tokens',
  ].every(key => usage[key] === undefined || Number.isFinite(usage[key])));
}

function hasValidToolInfo(info: unknown): boolean {
  return info === undefined || (isRecord(info) && hasOptionalStrings(info, 'name') && (
    info.error === undefined || (isRecord(info.error) && hasOptionalStrings(info.error, 'type', 'message'))
  ));
}

/** @internal */
export function parseAgyLine(line: string): AgyEvent | undefined {
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    return undefined;
  }
  if (!isRecord(value)) return undefined;

  if (value.event === 'init') {
    const init = isRecord(value.init) ? value.init : undefined;
    return {
      kind: 'init',
      ...(typeof value.conversation_id === 'string' ? { conversationId: value.conversation_id } : {}),
      ...(typeof init?.agent === 'string' ? { agent: init.agent } : {}),
      ...(typeof init?.model === 'string' ? { model: init.model } : {}),
    };
  }
  if (value.event === 'step_update') {
    const step = value.step_update;
    if (isRecord(step)
      && (step.step_index === undefined || Number.isFinite(step.step_index))
      && hasOptionalStrings(step, 'state', 'step_type', 'text_delta', 'thinking_delta', 'tool_name')
      && hasValidUsage(step.usage)
      && hasValidToolInfo(step.tool_info)) {
      return { kind: 'step', step };
    }
  }
  if (value.event === 'result') {
    const { event, ...fields } = value;
    const result = 'result' in fields ? fields.result : fields;
    if (isRecord(result)
      && hasOptionalStrings(result, 'conversation_id', 'status', 'response', 'error')
      && hasValidUsage(result.usage)) {
      return { kind: 'result', result };
    }
  }
  return undefined;
}

function signalGroup(pid: number, signal: NodeJS.Signals | 0): boolean {
  try {
    return process.kill(-pid, signal);
  } catch {
    return false;
  }
}

function trackGroup(pid: number): void {
  liveGroups.add(pid);
  if (exitListenerInstalled) return;
  exitListenerInstalled = true;
  process.once('exit', () => {
    for (const livePid of liveGroups) signalGroup(livePid, 'SIGKILL');
  });
}

export const startAgy: StartAgy = (options) => {
  let resolveExited!: () => void;
  const exited = new Promise<void>(resolve => { resolveExited = resolve; });
  let child: ChildProcessWithoutNullStreams | undefined;
  let stopping = false;
  let finished = false;
  let killTimer: NodeJS.Timeout | undefined;
  let pendingClose: (() => void) | undefined;
  let stderr = Buffer.alloc(0);
  let processError: string | undefined;
  let lineParts: Buffer[] = [];
  let lineBytes = 0;
  let oversized = false;

  const emit = (event: AgyEvent) => {
    try { options.onEvent(event); } catch { /* The listener cannot interrupt process cleanup. */ }
  };

  const send = (prompt: string) => {
    if (!child || stopping || finished || !child.stdin.writable) return;
    child.stdin.write(`${JSON.stringify({ event: 'user', message: { content: prompt } })}\n`);
  };

  const stop = () => {
    if (stopping || finished) return exited;
    stopping = true;
    const pid = child?.pid;
    if (pid !== undefined && signalGroup(pid, 'SIGTERM')) {
      killTimer = setTimeout(() => {
        killTimer = undefined;
        signalGroup(pid, 'SIGKILL');
        pendingClose?.();
      }, KILL_DELAY_MS);
    }
    return exited;
  };

  const emitLine = () => {
    if (lineBytes === 0) return;
    const line = lineParts.length === 1 ? lineParts[0] : Buffer.concat(lineParts, lineBytes);
    lineParts = [];
    lineBytes = 0;
    const event = line && parseAgyLine(line.toString('utf8'));
    if (event) emit(event);
  };

  const finish = (code: number | null, signal: NodeJS.Signals | null) => {
    if (finished) return;
    finished = true;
    if (killTimer) clearTimeout(killTimer);
    pendingClose = undefined;
    const pid = child?.pid;
    if (pid !== undefined) liveGroups.delete(pid);
    const tail = stderr.toString('utf8');
    const diagnostic = processError === undefined ? tail : [tail, processError].filter(Boolean).join('\n');
    emit({ kind: 'exit', code: processError === undefined ? code : null, signal, stderr: diagnostic });
    resolveExited();
  };

  const handle = { send, stop, exited };
  try {
    child = spawn(options.executable, agyArguments(options), {
      cwd: options.cwd,
      env: { ...process.env, NO_COLOR: '1' },
      stdio: 'pipe',
      detached: true,
    });
  } catch (error) {
    processError = error instanceof Error ? error.message : String(error);
    queueMicrotask(() => finish(null, null));
    return handle;
  }

  if (child.pid !== undefined) trackGroup(child.pid);
  child.stdin.on('error', () => {});
  child.stdout.on('data', (chunk: Buffer) => {
    if (oversized) return;
    for (let offset = 0; offset < chunk.length;) {
      const newline = chunk.indexOf(0x0a, offset);
      const end = newline === -1 ? chunk.length : newline;
      lineBytes += end - offset;
      if (lineBytes > MAX_LINE_BYTES) {
        oversized = true;
        lineParts = [];
        lineBytes = 0;
        void stop();
        return;
      }
      if (end > offset) lineParts.push(chunk.subarray(offset, end));
      if (newline !== -1) emitLine();
      offset = end + 1;
    }
  });
  child.stderr.on('data', (chunk: Buffer) => {
    if (chunk.length >= MAX_STDERR_BYTES) {
      stderr = Buffer.from(chunk.subarray(-MAX_STDERR_BYTES));
    } else {
      const remaining = MAX_STDERR_BYTES - chunk.length;
      stderr = Buffer.concat([stderr.subarray(-remaining), chunk]);
    }
  });
  child.on('error', (error) => { processError = error.message; });
  child.once('close', (code, signal) => {
    emitLine();
    const pid = child?.pid;
    // Closing the pipes does not prove that the rest of the process group exited.
    if (pid !== undefined && killTimer && signalGroup(pid, 0)) {
      pendingClose = () => finish(code, signal);
      return;
    }
    if (pid !== undefined && !stopping) signalGroup(pid, 'SIGKILL');
    finish(code, signal);
  });
  return handle;
};
