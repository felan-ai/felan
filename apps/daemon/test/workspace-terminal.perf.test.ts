import { EventEmitter, on, once } from 'node:events';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { HostAgentRuntime } from '@felan-ai/agent-core';
import {
  encodeFrame, encodeWorkspaceFrame, JsonLineDecoder, parseServerEnvelope, WorkspaceFrameDecoder,
  type ClientEnvelope, type Operation, type ResponseFor, type WorkspaceRequest, type WorkspaceResponse,
} from '@felan-ai/session-protocol';
import { expect, it } from 'vitest';
import { connectLocalIpc, protocolTarget } from '../src/client.js';
import { SessionServer } from '../src/daemon/server.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { requestId, serverFixture } from './fixtures/server.js';

const size = { cols: 80, rows: 24 };
const bulkBytes = 10 * 1024 * 1024;
const ready = '\x1e';
const probeFile = 'terminal-probe.cjs';
const startProbe = `exec node ${probeFile}\r`;
const probeSource = `process.stdin.setRawMode(true);
process.stdin.on('data', data => {
  process.stdout.write(data[0] === 33 ? Buffer.alloc(${bulkBytes}, 120) : data);
});
process.stdout.write(String.fromCharCode(${ready.charCodeAt(0)}));
`;

type Write = (text: string) => Promise<void>;

class Output {
  private readonly events = new EventEmitter<{ chunk: [string, number] }>();
  private readonly lifetime = new AbortController();

  constructor(readonly name: string) {}

  receive(text: string) { this.events.emit('chunk', text, performance.now()); }
  fail(error: unknown) { this.lifetime.abort(error); }

  async time(write: Write, input: string, complete: (text: string) => boolean): Promise<number> {
    const signal = AbortSignal.any([this.lifetime.signal, AbortSignal.timeout(20_000)]);
    const chunks = on(this.events, 'chunk', { signal });
    const start = performance.now();
    let bytes = 0;
    const receive = async () => {
      for await (const chunk of chunks) {
        const [text, at] = chunk as [string, number];
        bytes += Buffer.byteLength(text);
        if (complete(text)) return at - start;
      }
      throw new Error('Terminal output ended before the expected bytes arrived.');
    };
    try {
      const [elapsed] = await Promise.all([receive(), write(input)]);
      return elapsed;
    } catch (error) {
      const step = input === startProbe ? 'startup' : input === '!' ? '10 MiB transfer' : `echo of ${input}`;
      throw new Error(`${this.name} ${step} failed after receiving ${bytes} bytes.`, { cause: error });
    } finally { await chunks.return?.(); }
  }
}

type Fixture = Awaited<ReturnType<typeof serverFixture>>;

async function openSocketTerminal(fixture: Fixture, output: Output) {
  const target = fixture.owner.target;
  const socket = await connectLocalIpc(target);
  const lifetime = new AbortController();
  const lines = new JsonLineDecoder();
  const decoder = new WorkspaceFrameDecoder();
  const replies = new EventEmitter();
  const operations = new Map<string, Operation>();
  let channel: string | undefined;
  let terminalId: string | undefined;
  let nextSequence = 1;
  let offset = 0;
  const fail = (error: unknown) => { lifetime.abort(error); output.fail(error); socket.destroy(); };

  const send = async <O extends Operation>(request: Extract<ClientEnvelope, { op: O }>) => {
    const response = once(replies, request.id, { signal: lifetime.signal });
    operations.set(request.id, request.op);
    socket.write(encodeFrame(request));
    const [reply] = await response as [ResponseFor<O>];
    if (reply.outcome !== 'accepted') throw new Error(`${request.op}: ${reply.error.message}`);
    return reply.result;
  };

  socket.on('error', fail);
  socket.on('close', () => fail(new Error('Workspace socket closed.')));
  socket.on('data', chunk => {
    try {
      for (const data of lines.push(chunk)) {
        const re = data && typeof data === 'object' && 're' in data && typeof data.re === 'string' ? data.re : undefined;
        const envelope = parseServerEnvelope(data, re ? operations.get(re) : undefined);
        if ('re' in envelope) {
          operations.delete(envelope.re);
          replies.emit(envelope.re, envelope);
        } else if ('workspace' in envelope && envelope.workspace === channel) {
          const decoded = decoder.push(envelope.message);
          if (decoded.type === 'ack') continue;
          const ack = decoder.takeAcknowledgement();
          if (ack) void send<'workspace.send'>({ v: 1, id: requestId(), op: 'workspace.send', params: { channel, message: ack } }).catch(fail);
          const frame = decoded.frame;
          if (frame?.type === 'response') replies.emit(frame.re, frame);
          if (frame?.type === 'event' && frame.event === 'terminal.data') {
            if (terminalId !== undefined && frame.data.id !== terminalId) throw new Error('Output belongs to a different terminal.');
            if (frame.data.offset !== offset) throw new Error(`Terminal output gap at ${offset}. Received offset ${frame.data.offset}.`);
            offset += frame.data.data.length;
            output.receive(frame.data.data);
          }
          if (frame?.type === 'event' && frame.event === 'terminal.exit') throw new Error(`Terminal exited with code ${frame.data.exitCode}.`);
        }
      }
    } catch (error) { fail(error); }
  });

  const call = async <R extends WorkspaceRequest>(request: R) => {
    const messages = encodeWorkspaceFrame(request, nextSequence);
    const response = once(replies, request.id, { signal: lifetime.signal });
    const accepted = Promise.all(messages.map(message => send<'workspace.send'>({
      v: 1, id: requestId(), op: 'workspace.send', params: { channel: channel!, message },
    })));
    nextSequence += messages.length;
    const [[reply]] = await Promise.all([response as Promise<[WorkspaceResponse<R['method']>]>, accepted]);
    if (reply.method !== request.method) throw new Error(`Unexpected workspace response: ${reply.method}.`);
    if (reply.outcome !== 'accepted') throw new Error(`${request.method}: ${reply.error.message}`);
    return reply.result;
  };

  try {
    await send<'hello'>({ v: 1, id: 'hello', op: 'hello', params: {
      target: protocolTarget(target), protocol: 1, clientVersion: 'fixture', kind: 'headless', interactionKinds: [],
    } });
    ({ channel } = await send<'workspace.open'>({ v: 1, id: requestId(), op: 'workspace.open', session: fixture.root.sessionId, params: { access: 'control' } }));
    const { id } = await call({ type: 'request', id: requestId(), method: 'terminal.open', params: size });
    terminalId = id;
    return {
      write: async (data: string) => {
        await call({ type: 'request', id: requestId(), method: 'terminal.write', params: { id, data } });
      },
      close: () => { socket.destroy(); },
    };
  } catch (error) { socket.destroy(); throw error; }
}

function percentile(samples: number[], fraction: number) {
  const sorted = [...samples].sort((a, b) => a - b);
  return sorted[Math.ceil(sorted.length * fraction) - 1]!;
}

function timeBulk(output: Output, write: Write) {
  let bytes = 0;
  return output.time(write, '!', text => {
    bytes += text.length;
    if (!/^x+$/u.test(text) || bytes > bulkBytes) throw new Error(`Unexpected bulk terminal output at ${bytes} bytes.`);
    return bytes === bulkBytes;
  });
}

it.runIf(process.platform === 'darwin')('compares terminal echo and 10 MiB over the daemon socket against a direct PTY', async () => {
  const fixture = await serverFixture();
  const server = new SessionServer({ registry: fixture.registry, models: fixture.root.runtime.session.modelRuntime, version: 'fixture',
    configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => fixture.registry.assertAdmission() }) });
  try {
    await writeFile(join(fixture.cwd, probeFile), probeSource);
    await server.start();
    const runtime = new HostAgentRuntime(fixture.cwd, { sessionStorageRoot: fixture.directory, agentStorageRoot: fixture.directory });
    const direct = await runtime.terminals.startInteractive({ ...size, cwd: fixture.cwd });
    const stopReading = new AbortController();
    const directOutput = new Output('Direct PTY');
    const readDirect = (async () => {
      const decoder = new TextDecoder();
      let offset = 0;
      while (!stopReading.signal.aborted) {
        const { output, nextOffset, running } = await direct.read(offset, { waitMs: 1_000, signal: stopReading.signal });
        if (stopReading.signal.aborted) return;
        if (nextOffset - output.byteLength !== offset) throw new Error(`Direct PTY output gap at ${offset}.`);
        offset = nextOffset;
        if (output.length) directOutput.receive(decoder.decode(output, { stream: true }));
        if (!running) throw new Error('Direct PTY exited.');
      }
    })().catch(error => { directOutput.fail(error); });
    try {
      const daemonOutput = new Output('Daemon socket');
      const daemon = await openSocketTerminal(fixture, daemonOutput);
      try {
        const writeDirect: Write = text => direct.write(Buffer.from(text));
        await directOutput.time(writeDirect, startProbe, text => text.includes(ready));
        await daemonOutput.time(daemon.write, startProbe, text => text.includes(ready));
        const directEcho: number[] = [];
        const daemonEcho: number[] = [];
        for (let sample = 0; sample < 111; sample++) {
          const key = String.fromCharCode(97 + sample % 26);
          const directMs = await directOutput.time(writeDirect, key, text => text === key);
          const daemonMs = await daemonOutput.time(daemon.write, key, text => text === key);
          if (sample >= 10) { directEcho.push(directMs); daemonEcho.push(daemonMs); }
        }
        const directBulk: number[] = [];
        const daemonBulk: number[] = [];
        for (let sample = 0; sample < 3; sample++) {
          directBulk.push(await timeBulk(directOutput, writeDirect));
          daemonBulk.push(await timeBulk(daemonOutput, daemon.write));
        }
        const summarize = (echo: number[], bulk: number[]) => ({
          echoMedianMs: percentile(echo, 0.5), echoP95Ms: percentile(echo, 0.95), bulk10MiBMedianMs: percentile(bulk, 0.5),
        });
        const baseline = summarize(directEcho, directBulk);
        const viaDaemon = summarize(daemonEcho, daemonBulk);
        const echoMedianGapMs = viaDaemon.echoMedianMs - baseline.echoMedianMs;
        console.log(JSON.stringify({ directPty: baseline, daemonSocket: viaDaemon, echoMedianGapMs,
          bulk10MiBMedianGapMs: viaDaemon.bulk10MiBMedianMs - baseline.bulk10MiBMedianMs }));
        expect(echoMedianGapMs, 'Median echo overhead through the daemon socket in ms').toBeLessThanOrEqual(10);
      } finally { daemon.close(); }
    } finally {
      stopReading.abort();
      try { await direct.terminate(); }
      finally { await direct.dispose(); await readDirect; }
    }
  } finally {
    server.close();
    await server.settleCommands();
    await fixture.dispose();
  }
}, 90_000);
