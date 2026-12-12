import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { asRecord, readLines } from './lines.js';

const MAX_LINE_BYTES = 16 * 1024 * 1024;
const PROTOCOL_VERSIONS = ['2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05'];
// Felan's tools set their own limits and some wait on a person. Left at its defaults, Claude Code
// aborts a stdio tool call after 30 silent minutes and any tool call after about 28 hours. A
// per-server timeout replaces both and has to stay a valid timer delay, so it is a week.
const TOOL_CALL_TIMEOUT_MS = 7 * 24 * 60 * 60 * 1000;

const STDIO_SHIM = `
import { createConnection } from 'node:net';
const socket = createConnection(process.argv[1]);
socket.on('error', () => { process.exitCode = 1; });
socket.on('close', () => process.stdin.destroy());
process.stdout.on('error', () => socket.destroy());
process.stdin.pipe(socket);
socket.pipe(process.stdout);
`;

export interface McpToolServer {
  name: string;
  listTools(): { tools: { name: string; description: string; inputSchema: unknown }[] };
  callTool(params: Record<string, unknown> | undefined): Promise<unknown>;
}

export async function startToolBridge(servers: Record<string, McpToolServer>) {
  const prefix = 'felan-cc-mcp-';
  const maxSocketName = `${prefix}XXXXXX/0.sock`;
  const temp = resolve(tmpdir());
  const dir = await mkdtemp(join(Buffer.byteLength(join(temp, maxSocketName)) < 100 ? temp : '/tmp', prefix));
  const sockets = new Set<Socket>();
  const closeServers: Array<() => Promise<void>> = [];
  let closing: Promise<void> | undefined;

  async function cleanup(): Promise<void> {
    for (const socket of sockets) socket.destroy();
    try {
      await Promise.all(closeServers.map(close => close()));
    } finally {
      await rm(dir, { force: true, recursive: true });
    }
  }

  const mcpServers: Record<string, { type: 'stdio'; command: string; args: string[]; timeout: number }> = Object.create(null);
  try {
    for (const [index, [name, tools]] of Object.entries(servers).entries()) {
      const path = join(dir, `${index}.sock`);
      const server = createServer(socket => {
        sockets.add(socket);
        socket.on('error', () => socket.destroy());
        socket.once('close', () => sockets.delete(socket));
        const pending = new Map<string | number, symbol>();
        readLines(socket, MAX_LINE_BYTES, line => {
          let message: unknown;
          try { message = JSON.parse(line); } catch { return; }
          const request = asRecord(message);
          if (request?.jsonrpc !== '2.0' || typeof request.method !== 'string') return;
          const { id, method } = request;
          const params = asRecord(request.params);
          if (id === undefined && method === 'notifications/cancelled') {
            const cancelled = params?.requestId;
            if (typeof cancelled === 'string' || typeof cancelled === 'number') pending.delete(cancelled);
            return;
          }
          if ((typeof id !== 'string' && typeof id !== 'number') || pending.has(id)) return;
          const send = (payload: { result: unknown } | { error: { code: number; message: string } }) => {
            if (!socket.writable) return;
            let wire: string;
            try {
              wire = JSON.stringify({ jsonrpc: '2.0', id, ...payload });
            } catch {
              wire = JSON.stringify({ jsonrpc: '2.0', id, error: { code: -32603, message: 'Tool returned invalid JSON' } });
            }
            socket.write(`${wire}\n`);
          };
          switch (method) {
            case 'initialize':
              send({ result: {
                protocolVersion: PROTOCOL_VERSIONS.find(version => version === params?.protocolVersion) ?? PROTOCOL_VERSIONS[0],
                serverInfo: { name: tools.name, version: '1.0.0' },
                capabilities: { tools: {} },
              } });
              break;
            case 'ping':
              send({ result: {} });
              break;
            case 'tools/list':
              send({ result: tools.listTools() });
              break;
            case 'tools/call': {
              const call = Symbol();
              pending.set(id, call);
              const finish = (payload: Parameters<typeof send>[0]) => {
                if (pending.get(id) !== call) return;
                pending.delete(id);
                send(payload);
              };
              void tools.callTool(params).then(
                result => finish({ result }),
                (error: unknown) => finish({ error: {
                  code: -32602, message: error instanceof Error ? error.message : 'Tool call failed',
                } }),
              ).catch(() => socket.destroy());
              break;
            }
            default:
              send({ error: { code: -32601, message: 'Method not found' } });
          }
        });
      });
      closeServers.push(() => new Promise(done => server.close(() => done())));
      const listening = once(server, 'listening');
      server.listen(path);
      await listening;
      mcpServers[name] = {
        type: 'stdio', command: process.execPath, args: ['--input-type=module', '--eval', STDIO_SHIM, path],
        timeout: TOOL_CALL_TIMEOUT_MS,
      };
    }
    return { config: { mcpServers }, close: () => closing ??= cleanup() };
  } catch (error) {
    await cleanup();
    throw error;
  }
}
