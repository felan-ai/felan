import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { EventEmitter } from 'node:events';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { bounded } from '../perf-compare/isolation.mjs';
import { Screen } from './screen.mjs';

const helper = fileURLToPath(new URL('./pty.py', import.meta.url));
export const ms = ns => ns / 1e6;
// The helper passes on the raw wait status of the client: a signal in the low seven bits, else the exit code in the next byte.
export const clientExit = status => typeof status !== 'number' ? 'Client was not reaped'
  : status & 0x7f ? `Client ended by signal ${status & 0x7f}` : `Client exited with status ${status >> 8}`;

export class Terminal extends EventEmitter {
  constructor(side, args, signal) {
    super();
    const width = 120, height = 40;
    this.side = side;
    this.signal = signal;
    this.bytes = 0;
    this.commands = new Map();
    this.index = 0;
    this.stderr = '';
    this.lastChange = 0;
    this.screen = new Screen(width, height, input => { void this.send(input).catch(error => this.fail(error)); });
    this.text = this.screen.text();
    const argv = side.command([...side.client, '--daemon-runtime', side.rt, ...args]);
    const child = spawn('/usr/bin/python3', ['-I', helper], { cwd: side.workspace, env: side.env, stdio: ['pipe', 'pipe', 'pipe'] });
    this.child = child;
    this.done = new Promise(resolve => child.once('close', resolve));
    child.on('error', error => this.fail(error));
    child.stdin.on('error', error => { if (!this.closing) this.fail(error); });
    child.stderr.setEncoding('utf8').on('data', data => { this.stderr = (this.stderr + data).slice(-4096); });
    createInterface({ input: child.stdout }).on('line', line => {
      try { this.message(JSON.parse(line)); } catch (error) { this.fail(error); }
    });
    child.once('close', (code, sig) => {
      if (!this.closing) this.fail(Error(`${clientExit(this.exit)}, PTY helper exited (${code ?? sig}): ${this.stderr.trim()}`));
    });
    child.stdin.write(JSON.stringify({ argv, env: side.env, cwd: side.workspace, width, height }) + '\n');
  }
  fail(error) {
    this.error ??= error;
    for (const { reject } of this.commands.values()) reject(this.error);
    this.emit('change');
  }
  message([kind, a, b]) {
    if (kind === 'start') { this.pid = a; this.started = b; }
    else if (kind === 'sent') this.commands.get(a)?.resolve(b);
    else if (kind === 'exit') { this.exit = a; this.peak = b; }
    else {
      assert.equal(kind, 'data');
      const bytes = Buffer.from(b, 'base64');
      this.bytes += bytes.length;
      this.first ??= a;
      this.screen.feed(bytes);
      if (!this.screen.synced && !this.screen.pending) {
        const text = this.screen.text();
        if (text !== this.text) {
          this.text = text;
          this.frame = { at: a, bytes: this.bytes };
          this.lastChange = performance.now();
        }
      }
    }
    this.emit('change');
  }
  send(keys) {
    if (this.error) return Promise.reject(this.error);
    const index = this.index++;
    const command = new Promise((resolve, reject) => this.commands.set(index, { resolve, reject }));
    this.child.stdin.write(JSON.stringify([index, Buffer.from(keys).toString('base64')]) + '\n');
    return bounded(command, 5000, 'PTY input').finally(() => this.commands.delete(index));
  }
  wait(predicate, label, timeout = 12000) {
    let timer;
    let update, abort;
    return new Promise((resolve, reject) => {
      update = () => {
        try {
          this.signal.throwIfAborted();
          if (this.error) throw this.error;
          const value = predicate();
          if (value) resolve(value);
        } catch (error) { reject(error); }
      };
      abort = () => reject(this.signal.reason);
      this.on('change', update);
      this.signal.addEventListener('abort', abort, { once: true });
      timer = setTimeout(() => reject(Error(`${label} timed out`)), timeout);
      update();
    }).finally(() => {
      clearTimeout(timer);
      this.off('change', update);
      this.signal.removeEventListener('abort', abort);
    });
  }
  async stable(quietMs) {
    assert(this.frame, 'No visible PTY frame');
    const until = performance.now() + 5000;
    for (;;) {
      this.signal.throwIfAborted();
      if (this.error) throw this.error;
      const remaining = this.lastChange + quietMs - performance.now();
      if (remaining <= 0) return this.frame;
      if (performance.now() > until) throw Error(`Screen did not settle for ${quietMs} ms`);
      await new Promise(resolve => {
        const timer = setTimeout(() => { this.off('change', change); resolve(); }, remaining);
        const change = () => { clearTimeout(timer); resolve(); };
        this.once('change', change);
      });
    }
  }
  async close() {
    this.closing = true;
    if (this.child.exitCode === null && this.child.signalCode === null) this.child.stdin.end('[0,null]\n');
    try { await bounded(this.done, 2500, 'PTY shutdown'); }
    catch (error) {
      this.child.kill('SIGTERM');
      await bounded(this.done, 2500, 'PTY forced shutdown');
      throw error;
    }
    assert(typeof this.exit === 'number', `PTY did not reap client ${this.pid ?? ''}: ${this.stderr}`);
    return this.peak;
  }
}
