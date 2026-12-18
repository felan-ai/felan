import { execFile } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { describe, it } from 'vitest';

const execFileAsync = promisify(execFile);
const callbackModule = new URL('../dist/providers/mcp/callback-server.js', import.meta.url).href;

describe('packaged MCP callback dependency loading', () => {
  it('imports the public provider without loading the MCP client, core, or zod', async () => {
    await runCallbackScript(`
      await import('@felan-ai/felan/providers/mcp-callback');
      assert.deepEqual(loadedDependencies, []);
      assert.equal(listenerStarts, 0);
    `);
  }, 45_000);

  it('loads the client once on the first valid reservation and shares concurrent loads', async () => {
    await runCallbackScript(`
      const { reserveOAuthCallback } = await import(${JSON.stringify(callbackModule)});
      assert.equal(clientLoads, 0);
      const signal = new AbortController().signal;
      const uri = 'http://127.0.0.1:' + await availablePort() + '/callback';
      await assert.rejects(reserveOAuthCallback(uri, 'invalid', signal), /OAuth state is invalid/);
      await assert.rejects(reserveOAuthCallback(uri, 'a'.repeat(43), signal, 0), /timeout must be positive/);
      await assert.rejects(reserveOAuthCallback('https://example.test/callback', 'a'.repeat(43), signal), /loopback/);
      const aborted = AbortSignal.abort(new Error('already aborted'));
      await assert.rejects(reserveOAuthCallback(uri, 'a'.repeat(43), aborted), /already aborted/);
      assert.equal(clientLoads, 0);
      assert.equal(listenerStarts, 0);

      const reserve = async state => {
        const reservation = await reserveOAuthCallback(uri, state, signal);
        reservations.push(reservation);
        return reservation;
      };
      await Promise.all([reserve('a'.repeat(43)), reserve('b'.repeat(43))]);
      await reserve('c'.repeat(43));
      assert.equal(clientLoads, 1);
      assert.equal(listenerStarts, 1);
    `);
  }, 45_000);

  it('retries a failed client import without starting a listener for the failed reservation', async () => {
    await runCallbackScript(`
      const { reserveOAuthCallback } = await import(${JSON.stringify(callbackModule)});
      assert.equal(clientLoads, 0);
      const uri = 'http://127.0.0.1:' + await availablePort() + '/callback';
      const signal = new AbortController().signal;
      const failure = new Error('client import failed');
      beforeClientImport = () => { throw failure; };
      await assert.rejects(reserveOAuthCallback(uri, 'd'.repeat(43), signal), error => error === failure);
      assert.equal(clientImportAttempts, 1);
      assert.equal(clientLoads, 0);
      assert.equal(listenerStarts, 0);

      beforeClientImport = () => {};
      reservations.push(await reserveOAuthCallback(uri, 'd'.repeat(43), signal));
      assert.equal(clientImportAttempts, 2);
      assert.equal(clientLoads, 1);
      assert.equal(listenerStarts, 1);
    `);
  }, 45_000);

  it('checks cancellation again after importing the client and before starting a listener', async () => {
    await runCallbackScript(`
      const { reserveOAuthCallback } = await import(${JSON.stringify(callbackModule)});
      assert.equal(clientLoads, 0);
      const uri = 'http://127.0.0.1:' + await availablePort() + '/callback';
      const controller = new AbortController();
      const reason = new Error('aborted during client import');
      beforeClientImport = () => controller.abort(reason);
      await assert.rejects(reserveOAuthCallback(uri, 'e'.repeat(43), controller.signal), error => error === reason);
      assert.equal(clientLoads, 1);
      assert.equal(listenerStarts, 0);

      beforeClientImport = () => {};
      reservations.push(await reserveOAuthCallback(uri, 'e'.repeat(43), new AbortController().signal));
      assert.equal(clientLoads, 1);
      assert.equal(listenerStarts, 1);
    `);
  }, 45_000);
});

async function runCallbackScript(body: string): Promise<void> {
  await execFileAsync(process.execPath, ['--input-type=module', '--eval', `
    import assert from 'node:assert/strict';
    import http from 'node:http';
    import { registerHooks } from 'node:module';

    const clientEntry = import.meta.resolve('@modelcontextprotocol/client');
    const loadedDependencies = [];
    const reservations = [];
    let clientLoads = 0;
    let clientImportAttempts = 0;
    let beforeClientImport = () => {};
    registerHooks({
      resolve(specifier, context, nextResolve) {
        if (specifier === '@modelcontextprotocol/client') {
          clientImportAttempts += 1;
          beforeClientImport();
        }
        return nextResolve(specifier, context);
      },
      load(url, context, nextLoad) {
        if (url === clientEntry) clientLoads += 1;
        if (['/@modelcontextprotocol/client/', '/@modelcontextprotocol/core/', '/zod/'].some(path => url.includes(path))) {
          loadedDependencies.push(url);
        }
        return nextLoad(url, context);
      },
    });

    const listen = http.Server.prototype.listen;
    let listenerStarts = 0;
    http.Server.prototype.listen = function (...args) {
      listenerStarts += 1;
      return Reflect.apply(listen, this, args);
    };
    async function availablePort() {
      const server = http.createServer();
      await new Promise((resolve, reject) => {
        server.once('error', reject);
        Reflect.apply(listen, server, [0, '127.0.0.1', resolve]);
      });
      const address = server.address();
      await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
      assert.ok(address && typeof address !== 'string');
      return address.port;
    }

    try {
      ${body}
    } finally {
      for (const reservation of reservations) reservation.release();
      await Promise.allSettled(reservations.map(reservation => reservation.wait()));
    }
  `], {
    cwd: fileURLToPath(new URL('..', import.meta.url)),
    timeout: 30_000,
    maxBuffer: 1_048_576,
  });
}
