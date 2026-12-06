import { spawn } from 'node:child_process';
import { channel } from 'node:diagnostics_channel';
import { EventEmitter, once } from 'node:events';
import { mkdtemp, stat } from 'node:fs/promises';
import { createConnection } from 'node:net';
import type { Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import { describe, expect, it, vi } from 'vitest';
import type { ParkedCall } from '../src/contracts.js';
import { bridgeTools, removeSessionFiles, writeSessionFiles } from '../src/session-files.js';
import { createToolBridge } from '../src/tool-bridge.js';

function result(id: string | number, result: unknown) {
  return { jsonrpc: '2.0', id, result };
}

function toolResult(id: string | number, text: string, isError: boolean) {
  return result(id, { content: [{ type: 'text', text }], isError });
}

describe.skipIf(process.platform === 'win32')('Felan MCP tool bridge', () => {
  it('serves the generated shim and parks calls until reply, cancellation, or disconnect', async ({ onTestFinished }) => {
    const bridge = await createToolBridge();
    onTestFinished(bridge.close);
    expect((await stat(dirname(bridge.socketPath))).mode & 0o777).toBe(0o700);
    const dir = await mkdtemp(join(tmpdir(), 'felan-agy-session-'));
    onTestFinished(() => removeSessionFiles(dir));
    const tools = bridgeTools([
      { name: 'read-file', description: 'Read a file', parameters: { type: 'object', properties: { path: { type: 'string' } } } },
      { name: 'list-dir' },
    ]);
    bridge.setTools(tools);
    await writeSessionFiles({ dir, nodePath: process.execPath, socketPath: bridge.socketPath, systemPrompt: '', tools });

    // The shim can exit before the server observes the socket close.
    const serverSockets = channel('net.server.socket');
    let disconnected: Promise<void> | undefined;
    function observeSocket(message: unknown) {
      serverSockets.unsubscribe(observeSocket);
      const { socket } = message as { socket: Socket };
      disconnected = new Promise<void>(resolve => socket.once('close', resolve));
    }
    serverSockets.subscribe(observeSocket);
    onTestFinished(() => { serverSockets.unsubscribe(observeSocket); });

    const shimPath = join(dir, 'mcp-shim.mjs');
    function launchShim() {
      const child = spawn(process.execPath, [shimPath, bridge.socketPath], { stdio: ['pipe', 'pipe', 'inherit'] });
      const exited = once(child, 'close');
      onTestFinished(async () => {
        child.kill();
        await exited;
      });
      const responses = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
      return {
        child,
        exited,
        send(method: string, id?: string | number, params?: unknown) {
          child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
        },
        async receive(): Promise<unknown> {
          const line = await responses.next();
          if (line.done) throw new Error('The MCP shim closed before sending a response.');
          return JSON.parse(line.value);
        },
      };
    }
    const { child: shim, exited: shimExit, send, receive } = launchShim();

    send('server/discover', 1);
    expect(await receive()).toEqual({ jsonrpc: '2.0', id: 1, error: { code: -32601, message: 'Method not found' } });
    send('initialize', 'init', { protocolVersion: '2025-03-26' });
    expect(await receive()).toEqual(result('init', {
      protocolVersion: '2025-03-26', capabilities: { tools: {} }, serverInfo: { name: 'felan', version: '1' },
    }));
    shim.stdin.write('malformed JSON\n');
    send('notifications/initialized');
    send('tools/list', 2);
    expect(await receive()).toEqual(result(2, { tools: tools.map(tool => ({
      name: tool.mcpName, description: tool.description, inputSchema: tool.inputSchema,
    })) }));
    send('tools/call', 3, { name: 'read_file' });
    expect(await receive()).toEqual(toolResult(3, 'Felan is not accepting tool calls.', true));

    const calls = new EventEmitter();
    const removeListener = bridge.onCall(call => calls.emit('call', call));
    async function park(id: number, name: string, args: unknown): Promise<ParkedCall> {
      const next = once(calls, 'call');
      send('tools/call', id, { name, arguments: args });
      const [call] = await next as [ParkedCall];
      return call;
    }

    const first = await park(4, 'read_file', { path: 'example.md' });
    expect(first.tool).toEqual(tools[0]);
    expect(first.arguments).toEqual({ path: 'example.md' });
    expect(bridge.pending()).toEqual([first.id]);
    send('ping', 5);
    expect(await receive()).toEqual(result(5, {}));
    expect(bridge.reply(first.id, { text: 'file contents', isError: false })).toBe(true);
    expect(await receive()).toEqual(toolResult(4, 'file contents', false));
    expect(bridge.reply(first.id, { text: 'duplicate', isError: false })).toBe(false);

    send('tools/call', 6, { name: 'unknown' });
    expect(await receive()).toEqual(toolResult(6, 'Unknown tool: unknown', true));
    const second = await park(7, 'list_dir', []);
    expect(second.id).not.toBe(first.id);
    expect(second.arguments).toEqual({});
    expect(bridge.reply(second.id, { text: 'listing failed', isError: true })).toBe(true);
    expect(await receive()).toEqual(toolResult(7, 'listing failed', true));

    const cancelled = await park(8, 'read_file', {});
    const secondShim = launchShim();
    secondShim.send('notifications/cancelled', undefined, { requestId: 8 });
    secondShim.send('ping', 9);
    expect(await secondShim.receive()).toEqual(result(9, {}));
    expect(bridge.pending()).toEqual([cancelled.id]);
    send('notifications/cancelled', undefined, { requestId: 8 });
    send('ping', 9);
    expect(await receive()).toEqual(result(9, {}));
    expect(bridge.pending()).toEqual([]);
    expect(bridge.reply(cancelled.id, { text: 'cancelled', isError: false })).toBe(false);

    const abandoned = await park(10, 'read_file', {});
    expect(bridge.pending()).toEqual([abandoned.id]);
    if (!disconnected) throw new Error('The bridge did not accept the shim connection.');
    shim.stdin.end();
    expect(await shimExit).toEqual([0, null]);
    await disconnected;
    expect(bridge.reply(abandoned.id, { text: 'closed', isError: false })).toBe(false);
    expect(bridge.pending()).toEqual([]);
    removeListener();

    secondShim.send('tools/call', 11, { name: 'read_file' });
    expect(await secondShim.receive()).toEqual(toolResult(11, 'Felan is not accepting tool calls.', true));
    bridge.setTools([]);
    secondShim.send('tools/list', 12);
    expect(await secondShim.receive()).toEqual(result(12, { tools: [] }));
    await Promise.all([bridge.close(), bridge.close()]);
    expect(await secondShim.exited).toEqual([0, null]);
    await expect(stat(dirname(bridge.socketPath))).rejects.toMatchObject({ code: 'ENOENT' });

    const failedShim = spawn(process.execPath, [shimPath, bridge.socketPath], { stdio: 'ignore' });
    expect(await once(failedShim, 'close')).toEqual([1, null]);
  });

  it('uses a short Unix socket path and closes a connection with an oversized line', async ({ onTestFinished }) => {
    const root = await mkdtemp(join(tmpdir(), 'felan-agy-long-'));
    onTestFinished(() => removeSessionFiles(root));
    const longTmp = join(root, 'a'.repeat(100));
    vi.stubEnv('TMPDIR', longTmp);
    const bridge = await createToolBridge().finally(() => vi.unstubAllEnvs());
    onTestFinished(bridge.close);
    expect(bridge.socketPath).toMatch(/^\/tmp\/felan-agy-[^/]+\/mcp\.sock$/u);
    expect(Buffer.byteLength(bridge.socketPath)).toBeLessThan(100);

    const socket = createConnection(bridge.socketPath);
    onTestFinished(() => { socket.destroy(); });
    const closed = new Promise<void>(resolve => socket.once('close', resolve));
    await once(socket, 'connect');
    socket.on('error', () => {});
    socket.write(Buffer.alloc(8 * 1024 * 1024 + 1, 'a'));
    await closed;
    expect(socket.destroyed).toBe(true);
  });
});
