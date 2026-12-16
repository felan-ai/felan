import assert from 'node:assert/strict';
import { once, EventEmitter } from 'node:events';
import { createServer } from 'node:http';
import { proxyFixture } from './proxy-fixture.mjs';

const origin = 'http://127.0.0.1:39179';
const host = {
  id: '99633306-1f91-4a46-aca4-6bc6783a044f',
  teamId: '4c4bfdb8-684b-4ace-8510-7f471c567aeb',
  userId: '38dfdcc1-3a93-4fb9-939d-a29f96b62c84',
};
const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');
const token = `${encode({ alg: 'ES256', typ: 'JWT' })}.${encode({ exp: 4102444800 })}.fixture`;
const credential = 'fln_pat_fixture_session_compare';
const deviceCode = 'session-compare-fixture-device-code';
const userCode = 'BCDF-GHJK';
const publishableKey = 'sb_publishable_session_compare';
const pairingPath = '/api/v1/hosts/pairings';
const tokenPath = '/api/v1/hosts/token';
const rpc = '/rest/v1/rpc/';

export async function platformFixture(options) {
  const { WebSocketServer } = await import('../../../original/node_modules/.pnpm/ws@8.21.1/node_modules/ws/wrapper.mjs');
  const requests = [], frames = [], events = new EventEmitter();
  let failure, nextSocket = 0, hostSocket, command, expectedOutcome = 'accepted';
  const cursors = new Map();
  const commandId = '01a00000-0000-7000-8000-000000000001';
  function fail(error) {
    failure ??= error;
    events.emit('change');
  }
  const tunnelPorts = new Set();
  async function serve(req, res, forwarded = false) {
    try {
      if (options?.proxy) assert(forwarded || tunnelPorts.has(req.socket.remotePort), 'Platform request bypassed the configured proxy');
      assert.equal(req.method, 'POST');
      const parts = [];
      for await (const part of req) parts.push(part);
      const bytes = Buffer.concat(parts).toString('utf8');
      const body = JSON.parse(bytes);
      assert.equal(JSON.stringify(body), bytes, 'Platform request is not canonical JSON');
      const path = req.url;
      if (path === tokenPath) assert(req.headers.authorization === `Bearer ${credential}`, 'Unexpected fixture credential');
      if (path.startsWith(rpc)) {
        assert(req.headers.authorization === `Bearer ${token}`, 'Unexpected fixture token');
        assert.equal(req.headers.apikey, publishableKey);
      }
      let reply, held = false;
      switch (path) {
        case pairingPath:
          reply = { deviceCode, userCode, verificationUri: `${origin}/pair`, verificationUriComplete: `${origin}/pair?code=${userCode}`, interval: 1, expiresAt: 4102444800000 };
          break;
        case `${pairingPath}/poll`:
          assert.equal(body.deviceCode, deviceCode);
          reply = { credential, host };
          break;
        case tokenPath:
          reply = { token, host, expiresAt: 4102444800000, refreshAt: 4102444740000, supabase: { url: origin, publishableKey } };
          break;
        case `${rpc}host_register`:
          reply = null;
          break;
        case `${rpc}publish_session_events`: {
          const session = body.p_session.session;
          const acknowledged = cursors.get(session) ?? 0;
          for (const [index, event] of body.p_events.entries()) {
            assert.equal(event.session, session);
            assert.equal(event.seq, acknowledged + index + 1);
          }
          reply = acknowledged + body.p_events.length;
          held = options?.holdFirstPublication && !requests.some(row => row.path === path);
          if (!held) cursors.set(session, reply);
          break;
        }
        case `${rpc}claim_session_commands`:
          reply = command ? [command] : [];
          command = undefined;
          break;
        case `${rpc}complete_session_command`:
          assert.equal(body.p_id, commandId);
          assert.equal(body.p_outcome.re, commandId);
          assert.equal(body.p_outcome.outcome, expectedOutcome, JSON.stringify(body.p_outcome));
          reply = null;
          break;
        default:
          throw Error(`Unexpected platform request ${path}`);
      }
      requests.push({ path, method: req.method, headers: Object.fromEntries(['content-type', 'content-profile', 'x-client-info'].filter(k => req.headers[k]).map(k => [k, req.headers[k]])), body });
      if (!held) {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify(reply));
      }
      events.emit('change');
    } catch (error) {
      res.destroy();
      fail(error);
    }
  }
  const server = createServer(serve);
  const ws = new WebSocketServer({ server });
  ws.on('connection', (socket, req) => {
    const connection = ++nextSocket;
    frames.push({ connection, upgrade: req.url });
    socket.on('error', fail);
    socket.on('message', raw => {
      try {
        const body = raw.toString();
        const [join, ref, topic, event] = JSON.parse(body);
        assert(['phx_join', 'phx_leave'].includes(event), `Unexpected Phoenix event ${event}`);
        frames.push({ connection, event, body });
        if (event === 'phx_join' && topic === `realtime:host:${host.id}`) hostSocket = socket;
        socket.send(JSON.stringify([join, ref, topic, 'phx_reply', { status: 'ok', response: {} }]));
        events.emit('change');
      } catch (error) { fail(error); }
    });
  });
  server.listen(Number(new URL(origin).port), '127.0.0.1');
  await once(server, 'listening');
  const proxy = options?.proxy && await proxyFixture(origin, (req, res) => serve(req, res, true), port => tunnelPorts.add(port));
  function deliver(session, op, params, outcome) {
    assert(hostSocket?.readyState === 1 && !command);
    expectedOutcome = outcome;
    const now = Date.now();
    command = { id: commandId, host_id: host.id, session_id: session, requester_user_id: host.userId, op, params, state: 'claimed', created_at: now, claimed_at: now, expires_at: now + 600000 };
    hostSocket.send(JSON.stringify([null, null, `realtime:host:${host.id}`, 'broadcast', { type: 'broadcast', event: 'command', payload: { id: commandId, op } }]));
  }
  return {
    origin, hostId: host.id, requests, frames, proxyUrl: proxy?.url,
    // `seq` waits for a publish request that carries the event with that sequence number, however the daemon cut its requests.
    async wait({ path, event, count = 1, seq }) {
      assert(Boolean(path) !== Boolean(event));
      const signal = AbortSignal.timeout(10000);
      const published = () => requests.some(row => row.path === path && row.body.p_events?.some(e => e.seq === seq));
      try {
        for (;;) {
          if (failure) throw failure;
          if (seq !== undefined ? published()
            : (path ? requests.filter(row => row.path === path) : frames.filter(row => row.event === event)).length >= count) return;
          await once(events, 'change', { signal });
        }
      } catch (error) {
        throw Error(`Waiting for platform ${path ?? event} ${seq !== undefined ? `seq ${seq}` : `#${count}`}: ${error.message}`);
      }
    },
    prompt({ session, text }) {
      deliver(session, 'prompt', { text }, 'accepted');
    },
    invoke({ session, name, arguments: args, attachments, delivery, outcome = 'accepted' }) {
      const params = { name, arguments: args, ...(attachments && { attachments }), ...(delivery && { delivery }) };
      deliver(session, 'command.invoke', params, outcome);
    },
    verify() { if (failure) throw failure; },
    async close() {
      proxy?.close();
      for (const socket of ws.clients) socket.terminate();
      ws.close();
      await new Promise(resolve => server.close(resolve));
    },
  };
}
