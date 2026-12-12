import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { Readable } from 'node:stream';
import { stripVTControlCharacters } from 'node:util';
import type { Query, QueryOptions, SDKMessage, SDKUserMessage, SdkModelInfo } from '../sdk/types.js';
import { inspectHostClaudeCodeCli } from './detect.js';
import { asRecord, readLines } from './lines.js';
import { startToolBridge } from './tool-bridge.js';

const CONTROL_TIMEOUT_MS = 15_000;
const EXIT_GRACE_MS = 250;
const KILL_GRACE_MS = 2_000;
const MAX_LINE_BYTES = 32 * 1024 * 1024;
const MAX_BUFFERED_BYTES = 2 * MAX_LINE_BYTES;
const MAX_STDERR_CHARS = 8_192;

export class ClaudeCliOptionsError extends Error {
  constructor(version: string, detail: string) {
    super(`Claude Code ${version} did not accept Felan's options: ${detail}${detail.endsWith('.') ? '' : '.'}\n`
      + 'Claude models are unavailable in Felan until this is fixed. Other providers still work.\n'
      + 'Please report it: https://github.com/felan-ai/felan/issues/new');
  }
}

function cliArguments(options: QueryOptions, mcpConfig?: object): string[] {
  const args = ['--print', '--input-format', 'stream-json', '--output-format', 'stream-json', '--verbose'];
  if (options.thinking?.type === 'disabled') args.push('--thinking=disabled');
  if (options.effort) args.push(`--effort=${options.effort}`);
  if (options.maxTurns) args.push(`--max-turns=${options.maxTurns}`);
  if (options.model) args.push(`--model=${options.model}`);
  if (options.debugFile) args.push(`--debug-file=${options.debugFile}`);
  else if (options.debug) args.push('--debug');
  if (options.resume) args.push(`--resume=${options.resume}`);
  if (options.skills?.length) {
    args.push(`--allowedTools=${options.skills.map(name => `Skill(${name})`).join(',')}`);
  }
  if (options.tools) args.push(`--tools=${options.tools.join(',')}`);
  if (mcpConfig) args.push('--mcp-config', JSON.stringify(mcpConfig));
  if (options.settingSources) args.push(`--setting-sources=${options.settingSources.join(',')}`);
  if (options.strictMcpConfig) args.push('--strict-mcp-config');
  if (options.permissionMode) args.push(`--permission-mode=${options.permissionMode}`);
  if (options.includePartialMessages) args.push('--include-partial-messages');
  if (options.persistSession === false) args.push('--no-session-persistence');
  if (options.settings) args.push('--settings', JSON.stringify(options.settings));
  for (const [name, value] of Object.entries(options.extraArgs ?? {})) {
    args.push(value === null ? `--${name}` : `--${name}=${value}`);
  }
  return args;
}

function initializeRequest({ systemPrompt, skills }: QueryOptions) {
  return {
    subtype: 'initialize',
    ...(typeof systemPrompt === 'string'
      ? { systemPrompt: [systemPrompt] }
      : { appendSystemPrompt: systemPrompt?.append }),
    skills,
  };
}

function diagnostic(stderr: string, fallback: string): string {
  for (const line of [...stderr.split(/\r?\n/), fallback]) {
    const text = stripVTControlCharacters(line)
      .replace(/[\p{Cc}\p{Cf}]/gu, '')
      .replace(/\b(?:sk-ant-|Bearer\s+)\S+/gi, '[redacted]')
      .trim();
    if (text) return text.slice(0, 240);
  }
  return 'unknown response';
}

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

type Pending = {
  resolve(value: unknown): void;
  reject(error: Error): void;
  timer: ReturnType<typeof setTimeout>;
};

function sessionMessageValidity(row: Record<string, unknown>): boolean | undefined {
  switch (row.type) {
    case 'system':
      return typeof row.subtype === 'string';
    case 'assistant': {
      const content = asRecord(row.message)?.content;
      return Array.isArray(content) && content.every(block => typeof asRecord(block)?.type === 'string');
    }
    case 'user':
      return asRecord(row.message) !== undefined;
    case 'stream_event':
      return typeof asRecord(row.event)?.type === 'string';
    case 'rate_limit_event':
      return asRecord(row.rate_limit_info) !== undefined;
    case 'result':
      return typeof row.subtype === 'string' && (row.result === undefined || typeof row.result === 'string');
    default:
      return undefined;
  }
}

export const queryClaudeCode: Query = ({ prompt, options = {} }) => {
  const pending = new Map<string, Pending>();
  const output = new Readable({ objectMode: true, read() {} });
  output.on('error', () => {});
  const env = { ...(options.env ?? process.env) };
  delete env.NODE_OPTIONS;
  let version = options.cli?.version;
  let child: ChildProcessWithoutNullStreams | undefined;
  let childExited: Promise<void> | undefined;
  let tools: Awaited<ReturnType<typeof startToolBridge>> | undefined;
  let stderr = '';
  let stopped = false;
  let closed = false;
  let sawMessage = false;
  let bufferedBytes = 0;
  let sentTurns = 0;
  let receivedResults = 0;
  let inputDone = false;
  let terminateTimer: ReturnType<typeof setTimeout> | undefined;
  let killTimer: ReturnType<typeof setTimeout> | undefined;

  const protocolError = (detail: string) => new ClaudeCliOptionsError(version, diagnostic(stderr, detail));
  const shutdownTools = async () => { await tools?.close().catch(() => {}); };

  function stop(error?: Error): void {
    if (stopped) return;
    stopped = true;
    options.signal?.removeEventListener('abort', abort);
    for (const { reject, timer } of pending.values()) {
      clearTimeout(timer);
      reject(error ?? new Error('Claude Code session closed'));
    }
    pending.clear();
    if (error) output.destroy(error);
    else output.push(null);
    if (!child || closed) {
      void shutdownTools();
      return;
    }
    child.stdin.end();
    terminateTimer = setTimeout(() => child.kill('SIGTERM'), EXIT_GRACE_MS);
    killTimer = setTimeout(() => {
      child.kill('SIGKILL');
      child.stdout.destroy();
      child.stderr.destroy();
    }, EXIT_GRACE_MS + KILL_GRACE_MS);
    terminateTimer.unref();
    killTimer.unref();
  }

  function abort(): void {
    stop(new DOMException('Claude Code query aborted', 'AbortError'));
  }

  function send(message: object): Promise<void> {
    if (stopped || !child.stdin.writable) return Promise.reject(new Error('Claude Code input is closed'));
    return new Promise((resolve, reject) => {
      child.stdin.write(`${JSON.stringify(message)}\n`, error => error ? reject(error) : resolve());
    });
  }

  function requestControl(request: { subtype: string; settings?: unknown }): Promise<unknown> {
    if (!child || stopped) return Promise.reject(new Error('Claude Code session closed'));
    const id = randomUUID();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`no response to ${request.subtype}`));
      }, CONTROL_TIMEOUT_MS);
      timer.unref();
      pending.set(id, { resolve, reject, timer });
      void send({ type: 'control_request', request_id: id, request }).catch((error: unknown) => {
        // The CLI's exit can follow a broken pipe and supply the real diagnostic.
        if ((error as NodeJS.ErrnoException)?.code === 'EPIPE') return;
        clearTimeout(timer);
        pending.delete(id);
        reject(error);
      });
    });
  }

  function maybeEndInput(): void {
    if (inputDone && receivedResults >= sentTurns) child.stdin.end();
  }

  function receive(line: string): void {
    if (stopped || !line.trim()) return;
    let value: unknown;
    try { value = JSON.parse(line); } catch {
      stop(protocolError('expected a stream-JSON message'));
      return;
    }
    const row = asRecord(value);
    if (typeof row?.type !== 'string') {
      stop(protocolError('unrecognized stream-JSON message'));
      return;
    }
    if (row.type === 'control_response') {
      const response = asRecord(row.response);
      if (typeof response?.request_id !== 'string'
        || (response.subtype !== 'success' && response.subtype !== 'error')) {
        stop(protocolError('invalid control response'));
        return;
      }
      const request = pending.get(response.request_id);
      if (request) {
        pending.delete(response.request_id);
        clearTimeout(request.timer);
        if (response.subtype === 'success') request.resolve(response.response);
        else request.reject(new Error(typeof response.error === 'string' ? response.error : 'control request failed'));
      }
      return;
    }
    if (row.type === 'control_request') {
      if (typeof row.request_id !== 'string' || typeof asRecord(row.request)?.subtype !== 'string') {
        stop(protocolError('invalid control request'));
        return;
      }
      void send({ type: 'control_response', response: {
        subtype: 'error', request_id: row.request_id, error: 'Unsupported Claude Code control request',
      } }).catch(() => {});
      return;
    }
    const valid = sessionMessageValidity(row);
    if (valid === undefined) return;
    if (!valid) {
      stop(protocolError('unrecognized stream-JSON message'));
      return;
    }
    sawMessage = true;
    const bytes = Buffer.byteLength(line) + 1;
    bufferedBytes += bytes;
    if (bufferedBytes > MAX_BUFFERED_BYTES || output.readableLength >= 4096) {
      stop(protocolError('stream-JSON output exceeded the buffer limit'));
      return;
    }
    output.push({ message: row, bytes });
    if (row.type === 'result') {
      receivedResults++;
      maybeEndInput();
    }
  }

  async function pumpInput(): Promise<void> {
    const source: AsyncIterable<SDKUserMessage> = typeof prompt === 'string'
      ? (async function* (text: string) {
        yield { type: 'user', message: { role: 'user', content: [{ type: 'text', text }] }, parent_tool_use_id: null };
      })(prompt)
      : prompt;
    for await (const user of source) {
      if (stopped) return;
      if (user.priority !== 'next') sentTurns++;
      await send({ session_id: '', ...user });
      // Stdio MCP replies use a different pipe. Wait for the CLI to read past
      // the steer on its main input before acknowledging it to the bridge.
      if (user.priority === 'next') await requestControl({ subtype: 'get_settings' });
    }
    inputDone = true;
    if (!stopped) maybeEndInput();
  }

  async function start(): Promise<SdkModelInfo[]> {
    if (stopped) throw new DOMException('Claude Code query aborted', 'AbortError');
    const cli = options.cli ?? await inspectHostClaudeCodeCli(options.pathToClaudeCodeExecutable, env, options.signal);
    if (stopped) throw new Error('Claude Code session closed');
    if (cli.available === false) throw new Error(cli.reason);
    version = cli.version;
    if (options.mcpServers && Object.keys(options.mcpServers).length) {
      tools = await startToolBridge(options.mcpServers);
      if (stopped) {
        await shutdownTools();
        throw new Error('Claude Code session closed');
      }
    }
    child = spawn(cli.path, cliArguments(options, tools?.config), {
      cwd: options.cwd, env, shell: false, stdio: ['pipe', 'pipe', 'pipe'],
    });
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (text: string) => {
      if (stderr.length < MAX_STDERR_CHARS) stderr += text.slice(0, MAX_STDERR_CHARS - stderr.length);
      try { options.stderr?.(text); } catch { /* Diagnostics must not interrupt the query. */ }
    });
    child.stderr.on('error', () => {});
    child.stdin.on('error', () => {});
    child.stdout.on('error', error => stop(protocolError(error.message)));
    readLines(child.stdout, MAX_LINE_BYTES, receive);
    let spawnError: string | undefined;
    let drainTimer: ReturnType<typeof setTimeout> | undefined;
    child.on('error', error => { spawnError ??= error.message; });
    child.once('exit', () => {
      drainTimer = setTimeout(() => {
        child.stdout.destroy();
        child.stderr.destroy();
      }, EXIT_GRACE_MS);
      drainTimer.unref();
    });
    childExited = new Promise(done => child.once('close', (code, signal) => {
      closed = true;
      clearTimeout(drainTimer);
      clearTimeout(terminateTimer);
      clearTimeout(killTimer);
      const exit = spawnError ?? (signal ? `process exited on ${signal}` : `process exited with code ${code}`);
      if (!sawMessage || pending.size > 0) stop(protocolError(exit));
      else if (code !== 0 || receivedResults === 0 || !inputDone) stop(new Error(diagnostic(stderr, exit)));
      else stop();
      void shutdownTools().then(done);
    }));
    let rows: unknown;
    try {
      rows = asRecord(await requestControl(initializeRequest(options)))?.models;
    } catch (error) {
      throw stopped ? error : protocolError(describeError(error));
    }
    if (!Array.isArray(rows) || !rows.every(row => typeof asRecord(row)?.value === 'string')) {
      throw protocolError('initialize returned an invalid model list');
    }
    void pumpInput().catch((error: unknown) => {
      // EPIPE can precede the CLI's exit and stderr; report the exit instead.
      if ((error as NodeJS.ErrnoException)?.code !== 'EPIPE') stop(new Error(describeError(error)));
    });
    return rows as SdkModelInfo[];
  }

  if (options.signal?.aborted) abort();
  else options.signal?.addEventListener('abort', abort, { once: true });
  const models = start().catch((error: unknown) => {
    stop(error instanceof Error ? error : new Error(describeError(error)));
    throw error;
  });
  void models.catch(() => {});

  return {
    supportedModels: () => models,
    async interrupt() {
      if (!child || stopped) return;
      await requestControl({ subtype: 'interrupt' });
    },
    async applyFlagSettings(settings) {
      await models;
      await requestControl({ subtype: 'apply_flag_settings', settings });
    },
    close: () => stop(),
    async *[Symbol.asyncIterator]() {
      try {
        for await (const { message, bytes } of output as AsyncIterable<{ message: SDKMessage; bytes: number }>) {
          bufferedBytes -= bytes;
          yield message;
        }
      } finally {
        stop();
        await childExited;
      }
    },
  };
};
