import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { chmod, mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import type { Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { MCP_SERVER_NAME } from './contracts.js';
import type { BridgedTool, ParkedCall, ToolBridge, ToolReply } from './contracts.js';

const MAX_LINE_BYTES = 8 * 1024 * 1024;
const MAX_SOCKET_PATH_BYTES = 100;
const TEMP_PREFIX = 'felan-agy-';
const SOCKET_FILE = 'mcp.sock';

type RequestId = string | number | null;

interface ParkedRequest {
  readonly socket: Socket;
  readonly requestId: RequestId;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  return undefined;
}

function isRequestId(value: unknown): value is RequestId {
  return value === null || typeof value === 'string' || (typeof value === 'number' && Number.isFinite(value));
}

function toolResult({ text, isError }: ToolReply) {
  return { content: [{ type: 'text', text }], isError };
}

function writeMessage(socket: Socket, id: RequestId, message: { result: unknown } | { error: unknown }): void {
  socket.write(`${JSON.stringify({ jsonrpc: '2.0', id, ...message })}\n`);
}

function readLines(socket: Socket, receive: (line: string) => void): void {
  let parts: Buffer[] = [];
  let size = 0;
  socket.on('data', (chunk: Buffer) => {
    for (let offset = 0; offset < chunk.length && !socket.destroyed;) {
      const newline = chunk.indexOf(0x0a, offset);
      const part = chunk.subarray(offset, newline === -1 ? chunk.length : newline);
      size += part.length;
      if (size > MAX_LINE_BYTES) {
        socket.destroy();
        return;
      }
      if (newline === -1) {
        parts.push(part);
        return;
      }

      const line = parts.length ? Buffer.concat([...parts, part], size) : part;
      parts = [];
      size = 0;
      offset = newline + 1;
      receive(line.toString('utf8'));
    }
  });
}

export async function createToolBridge(): Promise<ToolBridge> {
  const tempRoot = resolve(tmpdir());
  const root = Buffer.byteLength(join(tempRoot, `${TEMP_PREFIX}XXXXXX`, SOCKET_FILE)) < MAX_SOCKET_PATH_BYTES
    ? tempRoot
    : '/tmp';
  const dir = await mkdtemp(join(root, TEMP_PREFIX));
  const socketPath = join(dir, SOCKET_FILE);
  const sockets = new Set<Socket>();
  const parked = new Map<string, ParkedRequest>();
  const idPrefix = `agy_${randomUUID()}_`;
  let nextCall = 0;
  let catalog = new Map<string, BridgedTool>();
  let listener: { onCall: (call: ParkedCall) => void } | undefined;

  function receive(socket: Socket, line: string): void {
    let request: Record<string, unknown> | undefined;
    try {
      request = asRecord(JSON.parse(line));
    } catch {
      return;
    }
    if (request?.jsonrpc !== '2.0' || typeof request.method !== 'string') return;

    const { id, method } = request;
    const params = asRecord(request.params);
    if (id === undefined && method === 'notifications/cancelled') {
      for (const [callId, call] of parked) {
        if (call.socket === socket && call.requestId === params?.requestId) parked.delete(callId);
      }
      return;
    }
    if (!isRequestId(id)) return;

    switch (method) {
      case 'initialize':
        writeMessage(socket, id, {
          result: {
            protocolVersion: params?.protocolVersion,
            capabilities: { tools: {} },
            serverInfo: { name: MCP_SERVER_NAME, version: '1' },
          },
        });
        break;
      case 'ping':
        writeMessage(socket, id, { result: {} });
        break;
      case 'tools/list':
        writeMessage(socket, id, {
          result: { tools: Array.from(catalog.values(), ({ mcpName, description, inputSchema }) => ({
            name: mcpName, description, inputSchema,
          })) },
        });
        break;
      case 'tools/call': {
        const name = typeof params?.name === 'string' ? params.name : '';
        const tool = catalog.get(name);
        if (!tool || !listener) {
          writeMessage(socket, id, { result: toolResult({
            text: tool ? 'Felan is not accepting tool calls.' : `Unknown tool: ${name}`,
            isError: true,
          }) });
          break;
        }

        const callId = `${idPrefix}${++nextCall}`;
        parked.set(callId, { socket, requestId: id });
        try {
          listener.onCall({ id: callId, tool, arguments: asRecord(params?.arguments) ?? {} });
        } catch {
          socket.destroy();
        }
        break;
      }
      default:
        writeMessage(socket, id, { error: { code: -32601, message: 'Method not found' } });
    }
  }

  const server = createServer(socket => {
    sockets.add(socket);
    socket.on('error', () => socket.destroy());
    socket.on('close', () => {
      sockets.delete(socket);
      for (const [id, call] of parked) {
        if (call.socket === socket) parked.delete(id);
      }
    });
    readLines(socket, line => receive(socket, line));
  });

  try {
    await chmod(dir, 0o700);
    const listening = once(server, 'listening');
    server.listen(socketPath);
    await listening;
  } catch (error) {
    await rm(dir, { recursive: true, force: true });
    throw error;
  }

  let closing: Promise<void> | undefined;
  async function close(): Promise<void> {
    for (const socket of sockets) socket.destroy();
    parked.clear();
    listener = undefined;
    try {
      await new Promise<void>((done, fail) => server.close(error => error ? fail(error) : done()));
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  }

  return {
    socketPath,
    setTools(tools) {
      catalog = new Map(tools.map(tool => [tool.mcpName, tool]));
    },
    onCall(onCall) {
      const registration = { onCall };
      listener = registration;
      return () => {
        if (listener === registration) listener = undefined;
      };
    },
    reply(id, reply) {
      const call = parked.get(id);
      if (!call) return false;
      parked.delete(id);
      if (call.socket.destroyed || !call.socket.writable) return false;
      writeMessage(call.socket, call.requestId, { result: toolResult(reply) });
      return true;
    },
    pending: () => [...parked.keys()],
    close: () => closing ??= close(),
  };
}
