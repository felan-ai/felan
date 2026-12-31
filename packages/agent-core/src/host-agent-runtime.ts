import { constants as bufferConstants } from 'node:buffer';
import { spawn, type ChildProcess } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { closeSync, constants as fsConstants, fstatSync, openSync } from 'node:fs';
import {
  access,
  appendFile,
  chmod,
  link,
  lstat,
  mkdir,
  open,
  opendir,
  readFile,
  readlink,
  realpath,
  rename,
  rm,
  rmdir,
  utimes,
  writeFile,
} from 'node:fs/promises';
import { constants as osConstants, homedir, userInfo } from 'node:os';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import { setTimeout as delay } from 'node:timers/promises';
import type { IDisposable, IPty } from '@lydell/node-pty';
import type {
  AgentRuntime,
  AgentRuntimeExecOptions,
  AgentRuntimeFileReadOptions,
  AgentRuntimeFileWriteOptions,
  AgentRuntimeListFilesOptions,
  AgentRuntimeInteractiveTerminal,
  AgentRuntimeInteractiveTerminalOptions,
  AgentRuntimeProcess,
  AgentRuntimeProcesses,
  AgentRuntimeProcessReadOptions,
  AgentRuntimeProcessSnapshot,
  AgentRuntimePrivateRuntime,
  AgentRuntimeShellOptions,
  AgentRuntimeShellProcessOptions,
  AgentRuntimeStdioProcess,
  AgentRuntimeStdioProcessOptions,
  AgentRuntimeStorage,
  AgentRuntimeStorageScope,
  AgentRuntimeTerminationSignal,
  AgentRuntimeTerminals,
  ExecResult,
} from './runtime.js';
import { fileListingGlobMatcher, normalizeFileListingPath } from './file-listing.js';
import type { Classifier } from './classifier/index.js';
import { createSilentLogger, type Logger } from './logger.js';
import type { RuntimeFiles, RuntimeFileInfo } from './runtime-files.js';

export type HostShellOptions = AgentRuntimeShellOptions;

export interface HostAgentRuntimeOptions {
  readonly host?: { readonly name: string; readonly version: string };
  readonly sessionStorageRoot: string;
  readonly agentStorageRoot: string;
  readonly agentDir?: string;
  readonly pathAccess?: 'workspace' | 'host';
  readonly posixShell?: string;
  readonly classifier?: Classifier;
  readonly logger?: Logger;
}

export class HostAgentRuntime implements AgentRuntime {
  readonly host?: { readonly name: string; readonly version: string };
  readonly #cwd: string;
  readonly #sessionStorage: AgentRuntimeStorage;
  readonly #agentStorage: AgentRuntimeStorage;
  readonly #sessionStorageRoot: string;
  readonly #agentStorageRoot: string;
  readonly #agentDir: string | undefined;
  readonly #pathAccess: 'workspace' | 'host';
  readonly #configuredPosixShell: string | undefined;
  #posixShell: Promise<string> | undefined;
  readonly classifier?: Classifier;
  readonly logger: Logger;
  readonly processes: AgentRuntimeProcesses;
  readonly privateRuntime: AgentRuntimePrivateRuntime;
  readonly terminals: AgentRuntimeTerminals & Required<Pick<AgentRuntimeTerminals, 'startInteractive'>>;
  readonly connectLoopbackWebSocket: NonNullable<AgentRuntime['connectLoopbackWebSocket']> = async (url, handlers) => {
    const { connectLoopbackWebSocket } = await import('./host-workspace-io.js');
    return connectLoopbackWebSocket(url, handlers);
  };
  readonly userHome?: string;
  readonly files: RuntimeFiles;

  constructor(cwd: string, options: HostAgentRuntimeOptions) {
    if (options.host) this.host = Object.freeze({ ...options.host });
    if (cwd.includes('\0')) {
      throw new Error('Runtime cwd cannot contain NUL bytes');
    }
    this.#cwd = resolve(cwd);
    if (options.pathAccess === 'host') this.userHome = homedir();
    this.#sessionStorageRoot = resolveStorageRoot(options.sessionStorageRoot);
    this.#agentStorageRoot = resolveStorageRoot(options.agentStorageRoot);
    this.#agentDir = options.agentDir === undefined ? undefined : resolveStorageRoot(options.agentDir);
    this.#pathAccess = options.pathAccess ?? 'workspace';
    this.#configuredPosixShell = validateConfiguredShell(options.posixShell);
    if (options.classifier !== undefined) this.classifier = options.classifier;
    this.logger = options.logger ?? createSilentLogger();
    this.#sessionStorage = createLocalRuntimeStorage(this.#sessionStorageRoot);
    this.#agentStorage = createLocalRuntimeStorage(this.#agentStorageRoot);
    this.processes = {
      startShell: async (command, processOptions) => this.#startShellProcess(command, processOptions),
      startStdio: async (command, args, processOptions) => this.#startStdioProcess(command, args, processOptions),
    };
    this.privateRuntime = { ensureDirectory: async (namespace) => this.#ensurePrivateRuntimeDirectory(namespace) };
    this.terminals = {
      startShell: async (command, terminalOptions) => this.#startShellTerminal(command, terminalOptions),
      startInteractive: async (terminalOptions) => this.#startInteractiveTerminal(terminalOptions),
    };
    const path = (value: string, allowRoot = true) => this.#resolveFilePath(value, allowRoot);
    this.files = {
      inspect: async value => fileInfo(await lstat(await path(value))),
      canonicalPath: async value => realpath(await path(value)),
      move: async (source, target) => moveFile(await path(source, false), await path(target, false)),
      removeEmptyDirectory: async value => rmdir(await path(value, false)),
      touch: async (value, modifiedAt) => utimes(await path(value), modifiedAt / 1000, modifiedAt / 1000),
      ensurePrivateDirectory: async (value, options) => {
        const resolved = await path(value);
        await mkdir(resolved, { recursive: options?.recursive ?? false, mode: 0o700 });
        if (!(await lstat(resolved)).isDirectory()) throw new Error('Expected a private directory');
        await chmod(resolved, 0o700);
      },
      snapshot: async (value, maxBytes) => {
        if (!Number.isSafeInteger(maxBytes) || maxBytes < 0) throw new Error('Invalid snapshot byte limit');
        const resolved = await path(value);
        const handle = await openNoFollow(resolved, fsConstants.O_RDONLY | fsConstants.O_NOFOLLOW | fsConstants.O_NONBLOCK);
        try {
          const info = fileInfo(await handle.stat());
          if (info.kind !== 'file') throw new Error('Expected a regular file');
          const content = Buffer.alloc(Math.min(info.size, maxBytes));
          let length = 0;
          while (length < content.length) {
            const { bytesRead } = await handle.read(content, length, content.length - length, length);
            if (!bytesRead) break;
            length += bytesRead;
          }
          const current = fileInfo(await lstat(resolved));
          if (!sameFileInfo(info, current) || length !== content.length) throw new Error('File changed while reading');
          return { info, content: new Uint8Array(content), truncated: info.size > maxBytes };
        } finally { await handle.close(); }
      },
      append: async (value, content, expected) => {
        const handle = await openNoFollow(await path(value), fsConstants.O_WRONLY | fsConstants.O_APPEND
          | fsConstants.O_NOFOLLOW | fsConstants.O_NONBLOCK | (expected ? 0 : fsConstants.O_CREAT), 0o600);
        try {
          const info = fileInfo(await handle.stat());
          if (info.kind !== 'file' || expected && !sameFileInfo(info, expected)) throw new Error('File changed before append');
          await handle.writeFile(content);
        } finally { await handle.close(); }
      },
    };
  }

  getEnvironmentVariable(name: string): string | undefined {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/u.test(name)) throw new Error('Invalid environment variable name.');
    return process.env[name];
  }

  get kind(): 'host' {
    return 'host';
  }

  get cwd(): string {
    return this.#cwd;
  }

  storage(scope: AgentRuntimeStorageScope = 'session'): AgentRuntimeStorage {
    if (scope === 'session') return this.#sessionStorage;
    if (scope === 'agent') return this.#agentStorage;
    throw new Error(`Unsupported runtime storage scope: ${String(scope)}`);
  }

  async exec(
    command: string,
    args: readonly string[],
    options?: AgentRuntimeExecOptions,
  ): Promise<ExecResult> {
    const literalArgs = [...args];
    const cwd = await this.#resolvePath(options?.cwd ?? this.#cwd);
    return this.#spawn(command, literalArgs, cwd, options, false, options?.env);
  }

  async shell(command: string, options?: HostShellOptions): Promise<ExecResult> {
    const env = options?.env ? { ...options.env } : undefined;
    const cwd = await this.#resolvePath(options?.cwd ?? this.#cwd);
    if (options?.shellFlavor === 'posix') {
      const shell = await this.#resolvePosixShell(cwd);
      return this.#spawn(shell, ['-c', command], cwd, options, false, env);
    }
    return this.#spawn(command, [], cwd, options, true, env);
  }

  #resolvePosixShell(cwd: string): Promise<string> {
    this.#posixShell ??= this.#findPosixShell(cwd);
    return this.#posixShell;
  }

  async #findPosixShell(cwd: string): Promise<string> {
    if (this.#configuredPosixShell) {
      if (await this.#isCompatiblePosixShell(this.#configuredPosixShell, cwd)) {
        return this.#configuredPosixShell;
      }
      throw new Error(`Configured POSIX shell is unavailable or cannot access the runtime cwd: ${this.#configuredPosixShell}`);
    }

    if (process.platform !== 'win32') return '/bin/sh';

    for (const candidate of windowsPosixShellCandidates(process.env)) {
      if (await this.#isCompatiblePosixShell(candidate, cwd)) return candidate;
    }
    throw new Error('POSIX shell is unavailable. Install Git Bash or configure HostAgentRuntime.posixShell.');
  }

  async #isCompatiblePosixShell(shell: string, cwd: string): Promise<boolean> {
    if (isAbsolute(shell)) {
      try {
        await access(shell);
      } catch {
        return false;
      }
    }
    const probe = `test -d ${quotePosixPath(cwd)} && printf '%s\\n' __FELAN_POSIX_SHELL__`;
    const result = await this.#spawn(shell, ['-c', probe], cwd, { timeout: 2_000 }, false);
    return !result.killed && result.code === 0 && result.stdout.trim() === '__FELAN_POSIX_SHELL__';
  }

  async readFile(path: string, options?: AgentRuntimeFileReadOptions): Promise<Uint8Array> {
    const resolvedPath = this.#pathAccess === 'host'
      ? resolveHostPath(this.#cwd, path)
      : await resolveReadablePath(
        this.#cwd,
        this.#sessionStorageRoot,
        this.#agentStorageRoot,
        path,
      );
    const content = options?.maxBytes === undefined
      ? await readFile(resolvedPath)
      : await readBoundedFile(resolvedPath, options.maxBytes);
    return new Uint8Array(content);
  }

  async writeFile(
    path: string,
    content: Uint8Array,
    options?: AgentRuntimeFileWriteOptions,
  ): Promise<void> {
    const copiedContent = content.slice();
    const resolvedPath = options?.noFollow || options?.readOnly
      ? await this.#resolveFilePath(path) : await this.#resolvePath(path);
    if (!options?.noFollow && !options?.readOnly) {
      await writeFile(resolvedPath, copiedContent, options?.exclusive ? { flag: 'wx' } : undefined);
      return;
    }
    const handle = await openNoFollow(resolvedPath, fsConstants.O_WRONLY | fsConstants.O_CREAT
      | (options.exclusive ? fsConstants.O_EXCL : 0) | fsConstants.O_NOFOLLOW | fsConstants.O_NONBLOCK,
      options.readOnly ? 0o400 : 0o600);
    try {
      if (!(await handle.stat()).isFile()) throw new Error('Expected a regular file');
      await handle.truncate(0);
      await handle.writeFile(copiedContent);
    } finally { await handle.close(); }
  }

  async listFiles(path: string, options?: AgentRuntimeListFilesOptions): Promise<string[]> {
    const resolvedPath = this.#pathAccess === 'host'
      ? resolveHostPath(this.#cwd, path)
      : await resolveReadablePath(
        this.#cwd,
        this.#sessionStorageRoot,
        this.#agentStorageRoot,
        path,
      );
    return listHostFiles(resolvedPath, options);
  }

  async mkdir(path: string, options?: { recursive?: boolean }): Promise<void> {
    const resolvedPath = await this.#resolvePath(path);
    await mkdir(resolvedPath, { recursive: options?.recursive ?? false });
  }

  async remove(path: string, options?: { recursive?: boolean }): Promise<void> {
    const resolvedPath = await this.#resolvePath(path, false);
    await rm(resolvedPath, { recursive: options?.recursive ?? false });
  }

  async watch(directory: string, onChange: () => void): ReturnType<NonNullable<AgentRuntime['watch']>> {
    const { watchDirectory } = await import('./host-workspace-io.js');
    return watchDirectory(await this.#resolvePath(directory), onChange);
  }

  async readAgentFile(path: string): Promise<Uint8Array> {
    if (!this.#agentDir) {
      throw Object.assign(new Error('Runtime agent directory is unavailable'), { code: 'ENOENT' });
    }
    const content = await readFile(await resolveContainedPath(this.#agentDir, path));
    return new Uint8Array(content);
  }

  async #startShellProcess(
    command: string,
    options?: AgentRuntimeShellProcessOptions,
  ): Promise<AgentRuntimeProcess> {
    const cwd = await this.#resolvePath(options?.cwd ?? this.#cwd);
    const shell = options?.shellFlavor === 'posix'
      ? await this.#resolvePosixShell(cwd)
      : windowsSystemCommand(options?.shell ?? defaultShell());
    const useShellOption = process.platform === 'win32' && isCmdShell(shell);
    const args = shellArguments(shell, command, options?.login ?? true);
    const taskkill = captureTaskkill();
    const child = spawn(useShellOption ? command : shell, useShellOption ? [] : args, {
      cwd,
      detached: process.platform !== 'win32',
      env: options?.env ? { ...process.env, ...options.env } : process.env,
      shell: useShellOption ? shell : false,
      stdio: [options?.stdin ? 'pipe' : 'ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });
    return new HostRuntimeProcess(child, taskkill);
  }

  async #startStdioProcess(
    command: string,
    args: readonly string[],
    options?: AgentRuntimeStdioProcessOptions,
  ): Promise<AgentRuntimeStdioProcess> {
    const cwd = await this.#resolvePath(options?.cwd ?? this.#cwd);
    const taskkill = captureTaskkill();
    const child = spawn(windowsSystemCommand(command), [...args], {
      cwd,
      detached: process.platform !== 'win32',
      env: options?.env ? { ...process.env, ...options.env } : process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });
    return new HostRuntimeStdioProcess(child, taskkill);
  }

  async #ensurePrivateRuntimeDirectory(namespace: string): Promise<string> {
    if (!/^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/u.test(namespace)) {
      throw new Error('Private runtime namespace must be a simple name');
    }
    const path = process.platform === 'win32'
      ? join(this.#agentStorageRoot, 'codebase-memory', 'runtime')
      : join('/tmp', namespace);
    if (process.platform !== 'win32') await assertTrustedTmp();
    try {
      await mkdir(path, { recursive: false, mode: 0o700 });
    } catch (error) {
      if (!isAlreadyExists(error)) throw error;
    }
    const stats = await lstat(path);
    if (!stats.isDirectory() || stats.isSymbolicLink()) {
      throw new Error(`Private runtime path is not a directory: ${path}`);
    }
    if (process.platform !== 'win32' && (stats.uid !== process.getuid?.() || (stats.mode & 0o7777) !== 0o700)) {
      throw new Error(`Private runtime directory has unsafe ownership or mode: ${path}`);
    }
    return path;
  }

  async #startShellTerminal(
    command: string,
    options?: AgentRuntimeShellProcessOptions,
  ): Promise<AgentRuntimeProcess> {
    const cwd = await this.#resolvePath(options?.cwd ?? this.#cwd);
    const shell = options?.shellFlavor === 'posix'
      ? await this.#resolvePosixShell(cwd)
      : windowsSystemCommand(options?.shell ?? defaultShell());
    const args = shellArguments(shell, command, options?.login ?? true);
    const terminalArgs = process.platform === 'win32' && isCmdShell(shell)
      ? `/d /s /c "${command}"`
      : args;
    return this.#spawnTerminal(shell, terminalArgs, cwd, terminalEnvironment(options?.env), 80, 24);
  }

  async #startInteractiveTerminal(options: AgentRuntimeInteractiveTerminalOptions): Promise<AgentRuntimeInteractiveTerminal> {
    const { cols, rows } = options;
    validateTerminalSize(cols, rows);
    const cwd = await this.#resolvePath(options.cwd ?? this.#cwd);
    const shell = process.platform === 'win32' ? defaultShell() : process.env.SHELL || userInfo().shell || '/bin/sh';
    // The viewer is always an xterm emulator. A daemon started without a terminal, or under TERM=dumb, must not pass that on.
    const env = { ...terminalEnvironment(), TERM: 'xterm-256color', ...options.env };
    return this.#spawnTerminal(shell, interactiveShellArguments(shell), cwd, env, cols, rows);
  }

  async #spawnTerminal(
    shell: string,
    args: string[] | string,
    cwd: string,
    env: Record<string, string>,
    cols: number,
    rows: number,
  ): Promise<HostRuntimeTerminal> {
    const pty = await loadPty();
    const terminal = pty.spawn(shell, args, {
      cwd,
      env,
      name: env.TERM ?? 'xterm-256color',
      cols,
      rows,
      encoding: null,
    });
    const handle = new HostRuntimeTerminal(terminal);
    try {
      handle.retainLinuxSlave();
      return handle;
    } catch (error) {
      const errors = [error];
      try { await handle.terminate('SIGKILL'); } catch (failure) { if (!errors.includes(failure)) errors.push(failure); }
      try { await handle.dispose(); } catch (failure) { if (!errors.includes(failure)) errors.push(failure); }
      if (errors.length > 1) throw new AggregateError(errors, 'Failed to clean up PTY startup.');
      throw error;
    }
  }

  async #resolveFilePath(path: string, allowRoot = true): Promise<string> {
    const absolute = resolveHostPath(this.#cwd, path);
    if (this.#pathAccess === 'host') return absolute;
    if (absolute === this.#cwd) return this.#resolvePath(path, allowRoot);
    const parent = await this.#resolvePath(dirname(absolute));
    return join(parent, basename(absolute));
  }

  async #resolvePath(path: string, allowRoot = true): Promise<string> {
    return this.#pathAccess === 'host'
      ? resolveHostPath(this.#cwd, path)
      : resolveContainedPath(this.#cwd, path, allowRoot);
  }

  async #spawn(
    command: string,
    args: string[],
    cwd: string,
    options: AgentRuntimeExecOptions | undefined,
    shell: boolean,
    env?: Readonly<Record<string, string>>,
  ): Promise<ExecResult> {
    if (options?.signal?.aborted) {
      return killedResult();
    }
    const maxBuffer = validateMaxBuffer(options?.maxBuffer);
    const maxOutputBytes = validateMaxOutputBytes(options?.maxOutputBytes);
    const captureLimit = maxBuffer === undefined
      ? maxOutputBytes
      : Math.min(maxOutputBytes ?? maxBuffer, maxBuffer);
    const taskkill = captureTaskkill();
    const input = options?.stdin;

    return new Promise((resolveResult) => {
      const executable = shell ? command : windowsSystemCommand(command);
      const spawnOptions = {
        cwd,
        detached: process.platform !== 'win32',
        env: env ? { ...process.env, ...env } : process.env,
        shell: shell && process.platform === 'win32' ? defaultShell() : shell,
        windowsHide: true,
      };
      const child = input === undefined
        ? spawn(executable, args, { ...spawnOptions, stdio: ['ignore', 'pipe', 'pipe'] })
        : spawn(executable, args, { ...spawnOptions, stdio: ['pipe', 'pipe', 'pipe'] });
      const stdout: Uint8Array[] = [];
      const stderr: Uint8Array[] = [];
      let capturedOutputBytes = 0;
      let outputBytes = 0;
      let outputTruncated = false;
      let maxBufferExceeded = false;
      let killed = false;
      let processError: Error | undefined;
      let timeout: ReturnType<typeof setTimeout> | undefined;
      let forceKillTimeout: ReturnType<typeof setTimeout> | undefined;

      const kill = (): void => {
        if (killed) return;
        killed = true;
        killChild(child, 'SIGTERM', taskkill);
        forceKillTimeout = setTimeout(() => killChild(child, 'SIGKILL', taskkill), 1_000);
        forceKillTimeout.unref();
      };

      const finish = (code: number | null): void => {
        if (timeout) clearTimeout(timeout);
        if (killed) killChild(child, 'SIGKILL', taskkill);
        if (forceKillTimeout) clearTimeout(forceKillTimeout);
        options?.signal?.removeEventListener('abort', kill);
        const exitCode = code || (processError ? 1 : 0);
        const decodeOutput = (chunks: Uint8Array[]): string => {
          const output = Buffer.concat(chunks);
          return outputTruncated
            ? new StringDecoder('utf8').write(output)
            : output.toString();
        };
        resolveResult({
          stdout: decodeOutput(stdout),
          stderr: decodeOutput(stderr) || processError?.message || '',
          code: maxBufferExceeded ? (exitCode || 1) : (killed ? 143 : exitCode),
          killed,
          ...(outputTruncated ? { truncated: true } : {}),
        });
      };

      const captureOutput = (chunk: Uint8Array, output: Uint8Array[]): void => {
        if (maxBufferExceeded) return;
        const captured = captureOutputChunk(chunk, captureLimit, capturedOutputBytes);
        capturedOutputBytes = captured.nextBytes;
        outputTruncated ||= captured.truncated;
        if (captured.chunk.length > 0) output.push(captured.chunk);
        if (maxBuffer === undefined) return;
        outputBytes += chunk.byteLength;
        if (outputBytes <= maxBuffer) return;
        maxBufferExceeded = true;
        child.stdout.destroy();
        child.stderr.destroy();
        kill();
      };
      child.stdout.on('data', (chunk: Uint8Array) => captureOutput(chunk, stdout));
      child.stderr.on('data', (chunk: Uint8Array) => captureOutput(chunk, stderr));
      child.once('error', (error) => {
        processError = error;
      });
      child.once('close', finish);
      child.stdin?.on('error', (error) => { processError ??= error; });
      child.stdin?.end(input);

      if (options?.signal) {
        options.signal.addEventListener('abort', kill, { once: true });
        if (options.signal.aborted) kill();
      }
      if (options?.timeout && options.timeout > 0) {
        timeout = setTimeout(kill, options.timeout);
        timeout.unref();
      }
    });
  }
}

const MAX_PROCESS_OUTPUT_BYTES = 8 * 1024 * 1024;

abstract class HostBufferedProcess implements AgentRuntimeProcess {
  protected readonly output: HostProcessOutput;
  #disposed = false;
  #termination: Promise<void> | undefined;

  constructor(output = new HostProcessOutput()) {
    this.output = output;
  }

  abstract get pid(): number | undefined;

  abstract write(content: Uint8Array): Promise<void>;

  read(
    afterOffset: number,
    options?: AgentRuntimeProcessReadOptions,
  ): Promise<AgentRuntimeProcessSnapshot> {
    return this.output.read(afterOffset, options);
  }

  async interrupt(): Promise<void> {
    if (!this.output.running) return;
    await this.sendSignal('SIGINT');
  }

  terminate(signal: AgentRuntimeTerminationSignal = 'SIGTERM'): Promise<void> {
    this.#termination ??= this.#terminate(signal);
    return this.#termination;
  }

  async dispose(): Promise<void> {
    if (this.#disposed) return;
    this.#disposed = true;
    try {
      await this.terminate();
    } finally {
      this.output.dispose();
      this.onDispose();
    }
  }

  protected get running(): boolean {
    return this.output.running;
  }

  protected appendOutput(chunk: Uint8Array): void {
    this.output.append(chunk);
  }

  protected complete(exitCode: number): void {
    this.output.complete(exitCode);
  }

  protected abstract sendSignal(signal: NodeJS.Signals): void | Promise<void>;

  protected onDispose(): void { }

  async #terminate(signal: AgentRuntimeTerminationSignal): Promise<void> {
    if (!this.output.running) return;
    try {
      await this.sendSignal(signal);
    } catch (error) {
      if (this.output.running) throw error;
    }
    if (signal === 'SIGKILL') {
      const forceDeadline = Date.now() + 1_000;
      while (this.output.running && Date.now() < forceDeadline) {
        await this.output.wait(Math.min(50, forceDeadline - Date.now()));
      }
      if (this.output.running) throw new Error('Process remained running after SIGKILL');
      return;
    }
    const deadline = Date.now() + 1_000;
    while (this.output.running && Date.now() < deadline) {
      await this.output.wait(Math.min(50, deadline - Date.now()));
    }
    if (!this.output.running) return;
    try {
      await this.sendSignal('SIGKILL');
    } catch (error) {
      if (this.output.running) throw error;
    }
    const forceDeadline = Date.now() + 1_000;
    while (this.output.running && Date.now() < forceDeadline) {
      await this.output.wait(Math.min(50, forceDeadline - Date.now()));
    }
    if (this.output.running) throw new Error('Process remained running after SIGKILL');
  }
}

class HostRuntimeProcess extends HostBufferedProcess {
  readonly #child: ChildProcess;
  readonly #taskkill: TaskkillCommand;
  #drainTimer: NodeJS.Timeout | undefined;
  #terminating = false;

  constructor(child: ChildProcess, taskkill: TaskkillCommand) {
    super();
    this.#child = child;
    this.#taskkill = taskkill;
    let exitCode: number | undefined;
    const complete = (code: number): void => {
      clearTimeout(this.#drainTimer);
      if (this.running) this.complete(code);
    };
    const append = (chunk: Uint8Array): void => {
      if (this.running) this.appendOutput(chunk);
    };
    child.stdout?.on('data', append);
    child.stderr?.on('data', append);
    child.once('error', (error) => this.appendOutput(Buffer.from(`${error.message}\n`)));
    child.once('exit', (code, signal) => {
      const result = code ?? signalExitCode(signal);
      exitCode = result;
      if (this.#terminating) return;
      // Background descendants can hold the pipes open after the shell exits.
      // Let ready pipe data reach the poll phase even after an event-loop stall.
      this.#drainTimer = setTimeout(() => {
        setImmediate(() => { if (!this.#terminating) complete(result); });
      }, 500);
      this.#drainTimer.unref();
    });
    child.once('close', (code, signal) => {
      complete(exitCode ?? code ?? signalExitCode(signal));
    });
  }

  get pid(): number | undefined {
    return this.#child.pid;
  }

  async write(content: Uint8Array): Promise<void> {
    if (!this.running) throw new Error('Process has exited');
    if (!this.#child.stdin) throw new Error('Process stdin is closed');
    await new Promise<void>((resolveWrite, rejectWrite) => {
      this.#child.stdin!.write(content, (error) => {
        if (error) rejectWrite(error);
        else resolveWrite();
      });
    });
  }

  protected sendSignal(signal: NodeJS.Signals): void | Promise<void> {
    if (signal !== 'SIGINT') {
      this.#terminating = true;
      clearTimeout(this.#drainTimer);
    }
    if (signal === 'SIGINT' && process.platform === 'win32') {
      return killChild(this.#child, 'SIGTERM', this.#taskkill, true);
    }
    return killChild(this.#child, signal, this.#taskkill, true);
  }
}

class HostRuntimeStdioProcess extends HostBufferedProcess implements AgentRuntimeStdioProcess {
  readonly #child: ChildProcess;
  readonly #taskkill: TaskkillCommand;
  readonly #stdout = new HostProcessOutput();
  readonly #stderr = new HostProcessOutput();
  #inputClosed = false;

  constructor(child: ChildProcess, taskkill: TaskkillCommand) {
    super();
    this.#child = child;
    this.#taskkill = taskkill;
    child.stdout?.on('data', (chunk: Uint8Array) => {
      this.appendOutput(chunk);
      this.#stdout.append(chunk);
    });
    child.stderr?.on('data', (chunk: Uint8Array) => this.#stderr.append(chunk));
    child.once('error', (error) => this.#stderr.append(Buffer.from(`${error.message}\n`)));
    child.once('close', (code, signal) => {
      const exitCode = code ?? signalExitCode(signal);
      this.complete(exitCode);
      this.#stdout.complete(exitCode);
      this.#stderr.complete(exitCode);
    });
  }

  get pid(): number | undefined { return this.#child.pid; }

  readStdout(afterOffset: number, options?: AgentRuntimeProcessReadOptions): Promise<AgentRuntimeProcessSnapshot> {
    return this.#stdout.read(afterOffset, options);
  }

  readStderr(afterOffset: number, options?: AgentRuntimeProcessReadOptions): Promise<AgentRuntimeProcessSnapshot> {
    return this.#stderr.read(afterOffset, options);
  }

  async write(content: Uint8Array): Promise<void> {
    if (!this.running || this.#inputClosed) throw new Error('Process stdin is closed');
    if (!this.#child.stdin) throw new Error('Process stdin is closed');
    await new Promise<void>((resolveWrite, rejectWrite) => {
      this.#child.stdin!.write(content, (error) => error ? rejectWrite(error) : resolveWrite());
    });
  }

  async closeInput(): Promise<void> {
    if (this.#inputClosed) return;
    this.#inputClosed = true;
    this.#child.stdin?.end();
  }

  protected sendSignal(signal: NodeJS.Signals): void | Promise<void> {
    if (signal === 'SIGINT' && process.platform === 'win32') {
      killChild(this.#child, 'SIGTERM', this.#taskkill);
      return;
    }
    return killChild(this.#child, signal, this.#taskkill, true);
  }

  protected override onDispose(): void {
    this.#stdout.dispose();
    this.#stderr.dispose();
  }
}

class HostRuntimeTerminal extends HostBufferedProcess implements AgentRuntimeInteractiveTerminal {
  readonly #terminal: IPty;
  readonly #dataSubscription: IDisposable;
  readonly #exitSubscription: IDisposable;
  #startupOutput = process.platform === 'win32';
  readonly #decoder = new TextDecoder();
  #slave: number | undefined;
  #slaveCloseError: unknown;

  constructor(terminal: IPty) {
    super();
    this.#terminal = terminal;
    this.#dataSubscription = terminal.onData((data) => {
      const raw = data as unknown;
      const text = typeof raw === 'string'
        ? raw
        : this.#decoder.decode(new Uint8Array(raw as Buffer), { stream: true });
      const output = this.#startupOutput ? stripWindowsPtyStartup(text) : text;
      if (this.#startupOutput && output !== undefined) this.#startupOutput = false;
      if (output) this.appendOutput(Buffer.from(output));
    });
    this.#exitSubscription = terminal.onExit(({ exitCode, signal }) => {
      this.#releaseSlave();
      this.complete(signal ? 128 + signal : exitCode);
    });
  }

  retainLinuxSlave(): void {
    if (process.platform !== 'linux') return;
    const path: unknown = Reflect.get(this.#terminal, '_pty');
    if (typeof path !== 'string' || !/^\/dev\/pts\/\d+$/u.test(path)) throw new Error('PTY slave path is unavailable.');
    const fd = openSync(path, fsConstants.O_RDWR | fsConstants.O_NOCTTY | fsConstants.O_NOFOLLOW);
    try {
      const stat = fstatSync(fd);
      if (!stat.isCharacterDevice() || stat.uid !== process.getuid?.()) throw new Error('PTY slave ownership is invalid.');
      // Linux can discard pending output on the last slave close, before the master reader drains it.
      this.#slave = fd;
    } catch (error) {
      try { closeSync(fd); }
      catch (failure) { throw new AggregateError([...new Set([error, failure])], 'PTY slave validation and cleanup failed.'); }
      throw error;
    }
  }

  get pid(): number {
    return this.#terminal.pid;
  }

  async resize(cols: number, rows: number): Promise<void> {
    validateTerminalSize(cols, rows);
    if (!this.running) throw new Error('Process has exited');
    this.#terminal.resize(cols, rows);
  }

  async write(content: Uint8Array): Promise<void> {
    if (!this.running) throw new Error('Process has exited');
    if (process.platform !== 'win32') {
      this.#terminal.write(Buffer.from(content));
      return;
    }
    const text = Buffer.from(content).toString();
    this.#terminal.write(text.replace(/\r?\n/gu, '\r\n'));
  }

  protected sendSignal(signal: NodeJS.Signals): void {
    if (process.platform === 'win32') {
      if (signal === 'SIGINT') this.#terminal.write('\u0003');
      else this.#terminal.kill();
      return;
    }
    try {
      process.kill(-this.#terminal.pid, signal);
    } catch (error) {
      if (!isNoSuchProcessError(error) && !isPermissionError(error)) throw error;
      if (this.running) this.#terminal.kill(signal);
    }
  }

  protected override onDispose(): void {
    this.#releaseSlave();
    this.#dataSubscription.dispose();
    this.#exitSubscription.dispose();
    if (this.#slaveCloseError !== undefined) throw this.#slaveCloseError;
  }

  #releaseSlave(): void {
    const fd = this.#slave;
    this.#slave = undefined;
    if (fd !== undefined) {
      try { closeSync(fd); } catch (error) { this.#slaveCloseError = error; }
    }
  }
}

class HostProcessOutput {
  readonly #listeners = new Set<() => void>();
  #buffer = Buffer.alloc(0);
  #bufferStartOffset = 0;
  #running = true;
  #disposed = false;
  #exitCode: number | undefined;

  get running(): boolean {
    return this.#running;
  }

  async read(
    afterOffset: number,
    options?: AgentRuntimeProcessReadOptions,
  ): Promise<AgentRuntimeProcessSnapshot> {
    const hasOutput = afterOffset < this.#bufferStartOffset + this.#buffer.length;
    if (!hasOutput && this.#running && (options?.waitMs ?? 0) > 0) {
      await this.wait(options!.waitMs!, options?.signal);
    }
    const bufferEndOffset = this.#bufferStartOffset + this.#buffer.length;
    const boundedAfter = Math.max(afterOffset, this.#bufferStartOffset);
    let output = this.#buffer.subarray(boundedAfter - this.#bufferStartOffset);
    if (options?.maxBytes !== undefined && output.length > options.maxBytes) {
      output = output.subarray(output.length - options.maxBytes);
    }
    return {
      output: new Uint8Array(output),
      nextOffset: bufferEndOffset,
      running: this.#running,
      ...(this.#exitCode === undefined ? {} : { exitCode: this.#exitCode }),
    };
  }

  append(chunk: Uint8Array): void {
    if (this.#disposed) return;
    this.#buffer = Buffer.concat([this.#buffer, chunk]);
    if (this.#buffer.length > MAX_PROCESS_OUTPUT_BYTES) {
      const removed = this.#buffer.length - MAX_PROCESS_OUTPUT_BYTES;
      this.#buffer = this.#buffer.subarray(removed);
      this.#bufferStartOffset += removed;
    }
    this.#notify();
  }

  complete(exitCode: number): void {
    if (!this.#running) return;
    this.#running = false;
    this.#exitCode = exitCode;
    this.#notify();
  }

  dispose(): void {
    this.#disposed = true;
    this.#bufferStartOffset += this.#buffer.length;
    this.#buffer = Buffer.alloc(0);
    this.#listeners.clear();
  }

  wait(waitMs: number, signal?: AbortSignal): Promise<boolean> {
    if (signal?.aborted || !this.#running) return Promise.resolve(!this.#running);
    return new Promise((resolveWait) => {
      let settled = false;
      const finish = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timeout);
        signal?.removeEventListener('abort', finish);
        this.#listeners.delete(finish);
        resolveWait(!this.#running);
      };
      const timeout = setTimeout(finish, waitMs);
      timeout.unref?.();
      this.#listeners.add(finish);
      signal?.addEventListener('abort', finish, { once: true });
    });
  }

  #notify(): void {
    for (const listener of this.#listeners) listener();
  }
}

export function createLocalRuntimeStorage(root: string): AgentRuntimeStorage {
  return {
    root,
    async readFile(path, options) {
      const resolvedPath = await resolveContainedPath(root, path);
      const content = options?.maxBytes === undefined
        ? await readFile(resolvedPath)
        : await readBoundedFile(resolvedPath, options.maxBytes);
      return new Uint8Array(content);
    },
    async writeFile(path, content) {
      const copiedContent = content.slice();
      await writeFile(await resolveContainedPath(root, path), copiedContent);
    },
    async replaceFile(path, content) {
      const copiedContent = new Uint8Array(content);
      const target = await resolveContainedPath(root, path, false);
      const temporaryPath = `${target}.${randomUUID()}.tmp`;
      const handle = await open(temporaryPath, 'wx');
      try {
        try {
          await handle.writeFile(copiedContent);
        } finally {
          await handle.close();
        }
        await moveFile(temporaryPath, target);
      } catch (error) {
        await rm(temporaryPath, { force: true });
        throw error;
      }
    },
    async appendFile(path, content) {
      const copiedContent = content.slice();
      await appendFile(await resolveContainedPath(root, path), copiedContent);
    },
    async listFiles(path, options) {
      const resolvedPath = await resolveContainedPath(root, path);
      return listHostFiles(resolvedPath, options);
    },
    async mkdir(path, options) {
      await mkdir(await resolveContainedPath(root, path), {
        recursive: options?.recursive ?? false,
      });
    },
    async remove(path, options) {
      await rm(await resolveContainedPath(root, path, false), {
        recursive: options?.recursive ?? false,
      });
    },
    async removeEmptyDirectory(path) {
      const target = resolveHostPath(root, path);
      assertContained(root, target, false);
      try {
        await resolveContainedPath(root, dirname(target));
        await rmdir(target);
        return true;
      } catch (error) {
        if (!(error instanceof Error) || !('code' in error)
          || error.code !== 'ENOENT' && error.code !== 'ENOTEMPTY' && error.code !== 'EEXIST') throw error;
        // Windows reports a regular file as missing, which would read as an already removed directory.
        if (error.code === 'ENOENT' && await lstat(target).then(info => !info.isDirectory(), () => false)) {
          throw Object.assign(new Error(`ENOTDIR: not a directory, rmdir '${target}'`), { code: 'ENOTDIR', syscall: 'rmdir', path: target });
        }
        return false;
      }
    },
  };
}

async function listHostFiles(
  root: string,
  options: AgentRuntimeListFilesOptions = {},
): Promise<string[]> {
  throwIfListingAborted(options.signal);
  const recursive = options.recursive ?? false;
  const maximumDepth = validateListingBound(
    'maxDepth',
    options.maxDepth,
    recursive ? Number.MAX_SAFE_INTEGER : 1,
  );
  const limit = validateListingBound('limit', options.limit, Number.MAX_SAFE_INTEGER);
  if (maximumDepth === 0 || limit === 0) {
    throwIfListingAborted(options.signal);
    const directory = await opendir(root);
    await directory.close();
    return [];
  }

  if (options.pattern !== undefined && typeof options.pattern !== 'string') {
    throw new Error('pattern must be a string');
  }
  const matcher = options.pattern === undefined
    ? undefined
    : fileListingGlobMatcher(options.pattern);
  const ignoreMatchers = (options.ignore ?? []).map((pattern) => {
    if (typeof pattern !== 'string') throw new Error('ignore patterns must be strings');
    return fileListingGlobMatcher(pattern);
  });

  const candidates = limit === Number.MAX_SAFE_INTEGER
    ? undefined
    : new BoundedPathHeap(limit);
  const unboundedResults: string[] = [];
  const addResult = (path: string): void => {
    if (candidates) candidates.push(path);
    else unboundedResults.push(path);
  };

  const visitDirectory = async (relativeDirectory = '', depth = 0): Promise<void> => {
    throwIfListingAborted(options.signal);
    const absoluteDirectory = relativeDirectory ? join(root, relativeDirectory) : root;
    if (relativeDirectory) {
      const stats = await lstat(absoluteDirectory);
      if (!stats.isDirectory()) return;
    }
    const directory = await opendir(absoluteDirectory);
    for await (const entry of directory) {
      throwIfListingAborted(options.signal);
      if (!entry.isDirectory() && !entry.isFile() && !options.includeOther) continue;
      const relativePath = relativeDirectory
        ? join(relativeDirectory, entry.name)
        : entry.name;
      const normalizedPath = normalizeFileListingPath(relativePath);
      const entryDepth = depth + 1;
      if (isIgnoredListingPath(normalizedPath, entry.isDirectory(), ignoreMatchers)) continue;

      if (entry.isDirectory()) {
        const canReturn = options.includeDirectories === true
          && (matcher?.test(normalizedPath) ?? true);
        if (canReturn) addResult(relativePath);
        const canDescend = recursive && entryDepth < maximumDepth;
        if (canDescend) await visitDirectory(relativePath, entryDepth);
      } else if (matcher?.test(normalizedPath) ?? true) {
        addResult(relativePath);
      }
    }
  };

  await visitDirectory();
  const results = candidates?.values() ?? unboundedResults;
  results.sort();
  return results;
}

function validateListingBound(name: string, value: number | undefined, fallback: number): number {
  const resolved = value ?? fallback;
  if (!Number.isSafeInteger(resolved) || resolved < 0) {
    throw new Error(`${name} must be a non-negative safe integer`);
  }
  return resolved;
}

function throwIfListingAborted(signal: AbortSignal | undefined): void {
  if (signal?.aborted) throw new Error('Operation aborted');
}

function isIgnoredListingPath(
  path: string,
  directory: boolean,
  matchers: readonly RegExp[],
): boolean {
  return matchers.some((matcher) => (
    matcher.test(path) || (directory && matcher.test(`${path}/`))
  ));
}

class BoundedPathHeap {
  readonly #entries: string[] = [];

  constructor(private readonly limit: number) { }

  push(entry: string): void {
    if (this.#entries.length >= this.limit) {
      if (entry >= this.#entries[0]!) return;
      this.#entries[0] = entry;
      this.#siftDown(0);
      return;
    }
    let index = this.#entries.push(entry) - 1;
    while (index > 0) {
      const parent = Math.floor((index - 1) / 2);
      if (this.#entries[parent]! >= entry) break;
      this.#entries[index] = this.#entries[parent]!;
      index = parent;
    }
    this.#entries[index] = entry;
  }

  values(): string[] {
    return [...this.#entries];
  }

  #siftDown(index: number): void {
    while (true) {
      const left = index * 2 + 1;
      if (left >= this.#entries.length) return;
      const right = left + 1;
      const child = right < this.#entries.length && this.#entries[right]! > this.#entries[left]!
        ? right
        : left;
      if (this.#entries[index]! >= this.#entries[child]!) return;
      [this.#entries[index], this.#entries[child]] = [this.#entries[child]!, this.#entries[index]!];
      index = child;
    }
  }
}

let ptyModule: Promise<typeof import('@lydell/node-pty')> | undefined;

function loadPty(): Promise<typeof import('@lydell/node-pty')> {
  ptyModule ??= import('@lydell/node-pty');
  return ptyModule;
}

function terminalEnvironment(overrides?: Readonly<Record<string, string>>): Record<string, string> {
  const env: Record<string, string> = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (value !== undefined) env[name] = value;
  }
  return { ...env, ...overrides };
}

function defaultShell(): string {
  if (process.platform === 'win32') {
    const shell = process.env.ComSpec ?? process.env.COMSPEC;
    if (shell === undefined) return windowsSystemCommand('cmd.exe');
    if (!isWindowsAbsolutePath(shell)) throw new Error('ComSpec must be an absolute Windows path');
    return shell;
  }
  return process.env.SHELL ?? '/bin/sh';
}

function isWindowsAbsolutePath(path: string): boolean {
  return /^[A-Za-z]:[\\/]/u.test(path) && !path.includes('\0');
}

function windowsSystemCommand(command: string): string {
  if (process.platform !== 'win32') return command;
  const name = command.toLowerCase().replace(/\.exe$/u, '');
  if (!['cmd', 'taskkill', 'explorer', 'curl', 'tar'].includes(name)) return command;
  const root = process.env.SystemRoot ?? process.env.SYSTEMROOT;
  if (!root || !isWindowsAbsolutePath(root)) throw new Error('SystemRoot must be an absolute Windows path');
  return name === 'explorer' ? join(root, 'explorer.exe') : join(root, 'System32', `${name}.exe`);
}

function shellArguments(shell: string, command: string, login: boolean): string[] {
  if (process.platform === 'win32' && isCmdShell(shell)) {
    return ['/d', '/s', '/c', command];
  }
  return login ? ['-l', '-c', command] : ['-c', command];
}

function isCmdShell(shell: string): boolean {
  return /(?:^|[\\/])cmd(?:\.exe)?$/iu.test(shell);
}

function interactiveShellArguments(shell: string): string[] {
  if (process.platform === 'win32') return [];
  const name = basename(shell);
  if (name === 'csh' || name === 'tcsh') return ['-l'];
  if (name === 'zsh') return ['-l', '-i', '-o', 'interactivecomments'];
  return ['-l', '-i'];
}

function validateTerminalSize(cols: number, rows: number): void {
  const valid = (value: number) => Number.isInteger(value) && value >= 1 && value <= 32_767;
  if (!valid(cols) || !valid(rows)) throw new Error('Invalid terminal size');
}

function stripWindowsPtyStartup(value: string): string | undefined {
  const marker = '\u001b[?9001h\u001b[?1004h';
  if (value === marker || marker.startsWith(value)) return undefined;
  return value.startsWith(marker) ? value.slice(marker.length) : value;
}

function validateConfiguredShell(shell: string | undefined): string | undefined {
  if (shell === undefined) return undefined;
  const normalized = shell.trim();
  if (normalized.length === 0) throw new Error('Configured POSIX shell cannot be empty');
  if (normalized.includes('\0')) throw new Error('Configured POSIX shell cannot contain NUL bytes');
  return normalized;
}

function windowsPosixShellCandidates(env: NodeJS.ProcessEnv): string[] {
  const candidates: string[] = [];
  const add = (candidate: string | undefined): void => {
    if (!candidate || candidate.includes('\0')) return;
    if (!candidates.some((existing) => existing.toLowerCase() === candidate.toLowerCase())) {
      candidates.push(candidate);
    }
  };

  add(env.FELAN_POSIX_SHELL);
  for (const entry of (env.Path ?? env.PATH ?? '').split(';')) {
    const directory = entry.trim();
    if (!directory) continue;
    add(join(directory, 'sh.exe'));
    add(join(directory, 'bash.exe'));
  }

  const roots = [
    env.ProgramW6432,
    env.ProgramFiles,
    env['ProgramFiles(x86)'],
    env.LOCALAPPDATA,
  ];
  for (const root of roots) {
    if (!root) continue;
    add(join(root, 'Git', 'bin', 'bash.exe'));
    add(join(root, 'Git', 'bin', 'sh.exe'));
    add(join(root, 'Git', 'usr', 'bin', 'bash.exe'));
    add(join(root, 'Git', 'usr', 'bin', 'sh.exe'));
  }
  return candidates;
}

function quotePosixPath(value: string): string {
  const normalized = process.platform === 'win32' ? value.replaceAll('\\', '/') : value;
  return `'${normalized.replaceAll("'", `'\\''`)}'`;
}

function signalExitCode(signal: NodeJS.Signals | null): number {
  if (!signal) return 1;
  return 128 + (osConstants.signals[signal] ?? 15);
}

function resolveStorageRoot(root: string): string {
  if (root.includes('\0')) throw new Error('Runtime storage root cannot contain NUL bytes');
  return resolve(root);
}

async function assertTrustedTmp(): Promise<void> {
  const stats = await lstat(await realpath('/tmp'));
  if (!stats.isDirectory() || stats.uid !== 0 || (stats.mode & 0o1777) !== 0o1777) {
    throw new Error('POSIX temporary directory is not a trusted sticky directory');
  }
}

function isAlreadyExists(error: unknown): boolean {
  return error instanceof Error && 'code' in error && error.code === 'EEXIST';
}

function resolveHostPath(cwd: string, path: string): string {
  if (path.includes('\0')) throw new Error('Paths cannot contain NUL bytes');
  return resolve(cwd, path);
}

async function resolveReadablePath(
  cwd: string,
  sessionStorageRoot: string,
  agentStorageRoot: string,
  path: string,
): Promise<string> {
  if (path.includes('\0')) throw new Error('Paths cannot contain NUL bytes');
  const resolvedPath = isAbsolute(path) ? resolve(path) : resolve(cwd, path);
  if (isContained(agentStorageRoot, resolvedPath)) {
    throw new Error(`Path is inside agent storage: ${resolvedPath}`);
  }
  if (isContained(cwd, resolvedPath)) {
    return resolveContainedPath(cwd, resolvedPath, true, agentStorageRoot);
  }
  if (isContained(sessionStorageRoot, resolvedPath)) {
    return resolveContainedPath(sessionStorageRoot, resolvedPath, true, agentStorageRoot);
  }
  throw new Error(`Path escapes runtime root: ${resolvedPath}`);
}

const MAX_SYMBOLIC_LINKS = 40;

async function resolveContainedPath(
  root: string,
  path: string,
  allowRoot = true,
  excludedRoot?: string,
): Promise<string> {
  if (path.includes('\0')) throw new Error('Paths cannot contain NUL bytes');

  const resolvedPath = isAbsolute(path) ? resolve(path) : resolve(root, path);
  assertContained(root, resolvedPath, allowRoot);
  if (excludedRoot && isContained(excludedRoot, resolvedPath)) {
    throw new Error(`Path is inside agent storage: ${resolvedPath}`);
  }

  const resolvedRoot = await realpath(root);
  const resolvedExcludedRoot = excludedRoot === undefined ? undefined : await realpath(excludedRoot);
  const segments = relative(root, resolvedPath).split(sep).filter(Boolean);
  let current = resolvedRoot;
  let links = 0;

  while (segments.length > 0) {
    const candidate = join(current, segments.shift()!);
    let stats;
    try {
      stats = await lstat(candidate);
    } catch (error) {
      if (!isMissingPathError(error)) throw error;
      current = resolve(candidate, ...segments);
      break;
    }
    if (!stats.isSymbolicLink()) {
      current = candidate;
      continue;
    }
    if (++links > MAX_SYMBOLIC_LINKS) throw new Error(`Too many symbolic links: ${candidate}`);
    const target = resolve(current, await readlink(candidate));
    assertContained(resolvedRoot, target, allowRoot);
    if (resolvedExcludedRoot && isContained(resolvedExcludedRoot, target)) {
      throw new Error(`Path is inside agent storage: ${target}`);
    }
    segments.unshift(...relative(resolvedRoot, target).split(sep).filter(Boolean));
    current = resolvedRoot;
  }

  assertContained(resolvedRoot, current, allowRoot);
  if (resolvedExcludedRoot && isContained(resolvedExcludedRoot, current)) {
    throw new Error(`Path is inside agent storage: ${current}`);
  }
  return resolvedPath;
}

function assertContained(root: string, path: string, allowRoot: boolean): void {
  const relativePath = relative(root, path);
  if (!isContained(root, path)) throw new Error(`Path escapes runtime root: ${path}`);
  if (!allowRoot && relativePath === '') throw new Error('The runtime root cannot be removed');
}

function isContained(root: string, path: string): boolean {
  const relativePath = relative(root, path);
  return relativePath === ''
    || (relativePath !== '..' && !relativePath.startsWith(`..${sep}`) && !isAbsolute(relativePath));
}

function isMissingPathError(error: unknown): boolean {
  return error instanceof Error
    && 'code' in error
    && (error.code === 'ENOENT' || error.code === 'ENOTDIR');
}

interface TaskkillCommand {
  readonly command: string;
  readonly env: NodeJS.ProcessEnv | undefined;
}

function captureTaskkill(): TaskkillCommand {
  return { command: windowsSystemCommand('taskkill.exe'), env: process.platform === 'win32' ? { ...process.env } : undefined };
}

function killChild(child: ChildProcess, signal: NodeJS.Signals, taskkill: TaskkillCommand, waitForExit = false): void | Promise<void> {
  if (child.pid === undefined) return;

  if (process.platform === 'win32') {
    const killer = spawn(taskkill.command, ['/pid', String(child.pid), '/T', '/F'], {
      env: taskkill.env,
      stdio: 'ignore',
      windowsHide: true,
      timeout: 5_000,
    });
    if (waitForExit) return new Promise<void>((resolveKill, rejectKill) => {
      killer.once('error', rejectKill);
      killer.once('close', code => {
        if (code === 0 || child.exitCode !== null || child.signalCode !== null) resolveKill();
        else rejectKill(new Error(`taskkill exited with code ${code}`));
      });
    });
    killer.once('error', () => {});
    killer.unref();
    return;
  }

  try {
    process.kill(-child.pid, signal);
    return;
  } catch (error) {
    if (!isNoSuchProcessError(error) && !isPermissionError(error)) throw error;
  }

  try {
    child.kill(signal);
  } catch (error) {
    if (!isNoSuchProcessError(error) && !isPermissionError(error)) throw error;
  }
}

function isNoSuchProcessError(error: unknown): boolean {
  return error instanceof Error && 'code' in error && error.code === 'ESRCH';
}

function isPermissionError(error: unknown): boolean {
  return error instanceof Error && 'code' in error && error.code === 'EPERM';
}

function killedResult(): ExecResult {
  return { stdout: '', stderr: '', code: 143, killed: true };
}

function validateMaxBuffer(value: number | undefined): number | undefined {
  if (value === undefined) return undefined;
  if (!Number.isInteger(value) || value < 0 || value > bufferConstants.MAX_STRING_LENGTH) {
    throw new RangeError(`maxBuffer must be an integer between 0 and ${bufferConstants.MAX_STRING_LENGTH} bytes`);
  }
  return value;
}

function validateMaxOutputBytes(value: number | undefined): number | undefined {
  if (value === undefined) return undefined;
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error('maxOutputBytes must be a non-negative safe integer');
  }
  return value;
}

function captureOutputChunk(
  chunk: Uint8Array,
  maximum: number | undefined,
  captured: number,
): { readonly chunk: Uint8Array; readonly nextBytes: number; readonly truncated: boolean } {
  if (maximum === undefined) {
    return { chunk, nextBytes: captured + chunk.byteLength, truncated: false };
  }
  const remaining = Math.max(0, maximum - captured);
  const retained = chunk.subarray(0, Math.min(remaining, chunk.byteLength));
  return {
    chunk: retained,
    nextBytes: captured + retained.byteLength,
    truncated: retained.byteLength < chunk.byteLength,
  };
}

async function readBoundedFile(path: string, maxBytes: number): Promise<Buffer> {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 0) {
    throw new Error('maxBytes must be a non-negative safe integer');
  }
  const handle = await open(path, 'r');
  try {
    const chunks: Buffer[] = [];
    let total = 0;
    while (total <= maxBytes) {
      const chunk = Buffer.allocUnsafe(Math.min(64 * 1024, maxBytes + 1 - total));
      const { bytesRead } = await handle.read(chunk, 0, chunk.length, null);
      if (bytesRead === 0) return Buffer.concat(chunks, total);
      chunks.push(chunk.subarray(0, bytesRead));
      total += bytesRead;
    }
    throw new Error(`File exceeds maximum size of ${maxBytes} bytes`);
  } finally {
    await handle.close();
  }
}

async function moveFile(source: string, target: string): Promise<void> {
  for (let attempt = 0; ; attempt++) {
    try { await rename(source, target); return; }
    catch (error) {
      if (process.platform !== 'win32' || attempt === 6 || !(error instanceof Error)
        || !('code' in error) || error.code !== 'EPERM' && error.code !== 'EBUSY') throw error;
      // Windows refuses atomic replacement while a snapshot reader still has the target open.
      await delay(10 * 2 ** attempt);
    }
  }
}

async function openNoFollow(path: string, flags: number, mode?: number): Promise<import('node:fs/promises').FileHandle> {
  if (process.platform !== 'win32') return open(path, flags, mode);
  const check = async () => {
    const stat = await lstat(path);
    if (stat.isSymbolicLink()) throw Object.assign(new Error(`Refusing to follow symbolic link: ${path}`), { code: 'ELOOP' });
    return stat;
  };
  for (let attempt = 0; ; attempt++) {
    let before: import('node:fs').Stats | undefined;
    let created = false;
    try { before = await check(); } catch (error) { if (!isMissingPathError(error)) throw error; }
    // Windows has no O_NOFOLLOW. Validate the opened identity before any content I/O.
    if (before) {
      if (flags & fsConstants.O_EXCL) throw Object.assign(new Error(`File already exists: ${path}`), { code: 'EEXIST' });
    } else if (flags & fsConstants.O_CREAT) {
      try { before = await createNoFollowFile(path, mode === undefined ? undefined : mode | 0o200); created = true; }
      catch (error) {
        if (!(flags & fsConstants.O_EXCL) && isAlreadyExists(error) && attempt < 6) continue;
        throw error;
      }
    }
    const handle = await open(path, flags & ~(fsConstants.O_CREAT | fsConstants.O_EXCL), mode);
    try {
      const info = fileInfo(await handle.stat());
      if (before && info.identity !== fileInfo(before).identity || info.identity !== fileInfo(await check()).identity) throw new Error('File changed while opening');
      if (created && mode !== undefined) await handle.chmod(mode);
      return handle;
    } catch (error) {
      await handle.close();
      throw error;
    }
  }
}

async function createNoFollowFile(path: string, mode?: number): Promise<import('node:fs').Stats> {
  const staging = join(dirname(path), `.felan-${randomUUID()}.tmp`);
  const handle = await open(staging, fsConstants.O_WRONLY | fsConstants.O_CREAT | fsConstants.O_EXCL, mode);
  try {
    const stat = await handle.stat();
    if (!stat.isFile()) throw new Error('Expected a regular staging file');
    try { await link(staging, path); }
    catch (error) {
      if (!(error instanceof Error) || !('code' in error)
        || error.code !== 'EISDIR' && error.code !== 'ENOTSUP' && error.code !== 'EXDEV') throw error;
      const direct = await open(path, fsConstants.O_WRONLY | fsConstants.O_CREAT | fsConstants.O_EXCL, mode);
      try { return await direct.stat(); }
      finally { await direct.close(); }
    }
    return stat;
  } finally {
    try { await handle.close(); }
    finally {
      // Crashes or persistent removal failures may leave staging names. Sweeping by prefix could delete another active creator's file.
      for (let attempt = 0; ; attempt++) {
        try { await rm(staging, { force: true }); break; }
        catch (error) {
          if (attempt === 3 || !(error instanceof Error) || !('code' in error)
            || error.code !== 'EPERM' && error.code !== 'EACCES' && error.code !== 'EBUSY') break;
          await delay(10 * 2 ** attempt);
        }
      }
    }
  }
}

function fileInfo(value: import('node:fs').Stats): RuntimeFileInfo {
  return { kind: value.isFile() ? 'file' : value.isDirectory() ? 'directory' : value.isSymbolicLink() ? 'symlink' : 'other',
    identity: `${value.dev}:${value.ino}:${value.birthtimeMs}`, size: value.size, modifiedAt: value.mtimeMs };
}

function sameFileInfo(left: RuntimeFileInfo, right: RuntimeFileInfo): boolean {
  return left.identity === right.identity && left.size === right.size && left.modifiedAt === right.modifiedAt;
}
