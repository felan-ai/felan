import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { describe, expect, it } from 'vitest';

const execFileAsync = promisify(execFile);

async function runScenario(body: string) {
  const { stdout } = await execFileAsync(process.execPath, ['--input-type=module', '--eval', String.raw`
    import { registerHooks } from 'node:module';
    const loaded = [];
    let clientImports = 0;
    let failNextImport = false;
    registerHooks({
      resolve(specifier, context, next) {
        if (specifier === '@modelcontextprotocol/client') {
          clientImports += 1;
          if (failNextImport) {
            failNextImport = false;
            throw new Error('MCP client import failed');
          }
        }
        return next(specifier, context);
      },
      load(url, context, next) {
        if (/\/(?:@modelcontextprotocol\/(?:client|core)|zod)\//u.test(url)) loaded.push(url);
        return next(url, context);
      },
    });
    ${body}
  `], { cwd: new URL('..', import.meta.url), maxBuffer: 1024 * 1024 });
  return JSON.parse(stdout);
}

describe('MCP client loading', () => {
  it('keeps the built extension and service entries free of MCP and zod modules', async () => {
    const result = await runScenario(`
      await import('@felan-ai/ext-mcp');
      await import('@felan-ai/ext-mcp/service');
      const { mcpErrorDiagnostic } = await import('./dist/boundary.js');
      mcpErrorDiagnostic(new Error('Invalid MCP parameters'));
      console.log(JSON.stringify({ loaded, clientImports }));
    `);

    expect(result).toEqual({ loaded: [], clientImports: 0 });
  }, 30_000);

  it('reports a failed import as a connection failure, retries, and reuses the loaded client', async () => {
    const result = await runScenario(`
      await import('@felan-ai/ext-mcp');
      const { McpManager } = await import('./dist/manager.js');
      const server = { name: 'docs', url: 'https://mcp.example.test/mcp', auth: 'oauth', transport: 'streamable-http' };
      const oauth = {
        providerFor: async () => ({
          tokens: async () => ({ access_token: 'fixture', token_type: 'bearer' }),
          clientInformation: async () => ({ client_id: 'fixture' }),
        }),
        authenticate: async () => ({ status: 'authenticated' }),
        logout: async () => {},
        close: async () => {},
      };
      const fetchFn = async (_input, init) => {
        if (init?.method !== 'POST') return new Response(null, { status: 405 });
        const request = JSON.parse(init.body);
        if (request.id === undefined) return new Response(null, { status: 202 });
        const result = request.method === 'initialize'
          ? { protocolVersion: request.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'fixture', version: '1' } }
          : request.method === 'tools/list'
            ? { tools: [{ name: 'lookup', inputSchema: { type: 'object' } }] }
            : { content: [{ type: 'text', text: 'found' }] };
        return new Response(JSON.stringify({ jsonrpc: '2.0', id: request.id, result }), {
          headers: { 'content-type': 'application/json' },
        });
      };
      const manager = new McpManager([server], oauth, new AbortController().signal, undefined, fetchFn);
      const cold = { loaded: [...loaded], clientImports };
      failNextImport = true;
      let failure;
      try { await manager.listTools('docs'); } catch (error) { failure = error.message; }
      const failedStatus = manager.statuses();
      const [first, concurrent] = await Promise.all([manager.listTools('docs'), manager.listTools('docs')]);
      const called = await manager.callTool('docs', 'lookup', {});
      const firstUseLoads = loaded.length;
      await manager.closeServer('docs');
      const reconnected = await manager.listTools('docs');
      await manager.close();
      console.log(JSON.stringify({ cold, failure, failedStatus, first, concurrent, called, reconnected,
        firstUseLoads, finalLoads: loaded.length, clientImports,
        clientEntryLoads: loaded.filter(url => url.endsWith('/client/dist/index.mjs')).length,
      }));
    `);

    expect(result.cold).toEqual({ loaded: [], clientImports: 0 });
    expect(result.failure).toBe('MCP client import failed');
    expect(result.failedStatus).toEqual([{ server: 'docs', status: 'failed', toolCount: 0 }]);
    expect(result.first).toMatchObject([{ name: 'lookup' }]);
    expect(result.concurrent).toEqual(result.first);
    expect(result.reconnected).toEqual(result.first);
    expect(result.called).toMatchObject({ content: [{ type: 'text', text: 'found' }] });
    expect(result.firstUseLoads).toBeGreaterThan(0);
    expect(result.finalLoads).toBe(result.firstUseLoads);
    expect(result.clientImports).toBe(2);
    expect(result.clientEntryLoads).toBe(1);
  }, 30_000);

  it('loads once for OAuth and preserves OAuth cancellation and structured error diagnostics', async () => {
    const result = await runScenario(`
      await import('@felan-ai/ext-mcp');
      const { createLocalMcpOAuthHost } = await import('./dist/oauth-host.js');
      const { loadedMcpClient } = await import('./dist/client.js');
      const { mcpErrorDiagnostic } = await import('./dist/boundary.js');
      const signal = new AbortController().signal;
      const server = { name: 'docs', url: 'https://mcp.example.test/mcp', auth: 'oauth', transport: 'auto' };
      let denied = false;
      let releases = 0;
      const session = await createLocalMcpOAuthHost('/agent', {}, {
        secrets: { read: async () => undefined, write: async () => {}, remove: async () => {} },
        canAuthorize: () => true,
        presentAuthorization: async () => {},
        reserveCallback: async redirectUri => ({ redirectUri, wait: async () => ({ code: 'fixture' }), release() { releases += 1; } }),
        runOAuth: async () => {
          if (denied) throw new (loadedMcpClient().OAuthError)('access_denied', 'User denied access');
          return 'AUTHORIZED';
        },
      }).createSession({ sessionId: 'fixture', signal });
      const cold = { loaded: [...loaded], clientImports };
      const context = { reason: 'explicit', signal, extensionContext: {} };
      const first = await session.authenticate(server, context);
      const firstUseLoads = loaded.length;
      denied = true;
      const second = await session.authenticate(server, context);
      const { OAuthError, SdkHttpError } = loadedMcpClient();
      const oauthDiagnostic = mcpErrorDiagnostic(new AggregateError([new OAuthError('invalid_grant', 'Grant expired')]));
      const httpDiagnostic = mcpErrorDiagnostic(new SdkHttpError('http_error', 'Service unavailable', { status: 503 }));
      await session.close();
      console.log(JSON.stringify({ cold, first, second, releases, firstUseLoads, finalLoads: loaded.length,
        clientImports, oauthDiagnostic, httpDiagnostic }));
    `);

    expect(result.cold).toEqual({ loaded: [], clientImports: 0 });
    expect(result.first).toEqual({ status: 'authenticated' });
    expect(result.second).toEqual({ status: 'cancelled', message: 'OAuth authentication for docs was cancelled.' });
    expect(result.releases).toBe(2);
    expect(result.firstUseLoads).toBeGreaterThan(0);
    expect(result.finalLoads).toBe(result.firstUseLoads);
    expect(result.clientImports).toBe(1);
    expect(result.oauthDiagnostic).toMatchObject({ category: 'oauth', code: 'invalid_grant' });
    expect(result.httpDiagnostic).toEqual({ category: 'http', code: 'http_error', status: 503, message: 'Service unavailable' });
  }, 30_000);
});
