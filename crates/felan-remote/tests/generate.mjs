import assert from "node:assert/strict";
import { createECDH, createPrivateKey, createPublicKey, randomUUID, sign, verify } from "node:crypto";
import http from "node:http";
import { mkdtempSync, realpathSync, mkdirSync, rmSync, existsSync, writeFileSync } from "node:fs";
import { resolve, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { wsModuleUrl } from "../../../migration/tools/original/packages.mjs";
import { fixtureRandom } from "../../../migration/tools/recorders/random.mjs";
const randomBytes = fixtureRandom('remote-exchange');
const repo = fileURLToPath(new URL("../../../original/", import.meta.url));
const module = (path) => new URL(`../../../original/${path}`, import.meta.url);
if (!existsSync(join(repo, "apps/daemon/dist/remote/connector.js"))) {
  console.warn("SKIP: build the TypeScript daemon before recording");
  process.exit(0);
}
const root = realpathSync(mkdtempSync("/tmp/felan-remote-record-"));
process.env.HOME = join(root, "home");
process.env.FELAN_AGENT_DIR = join(root, "agent");
process.env.TMPDIR = join(root, "tmp");
for (const dir of [process.env.HOME, process.env.FELAN_AGENT_DIR, process.env.TMPDIR, join(root, "runtime")]) mkdirSync(dir);
let server, connector, db, ws;
try {
  const { RemoteConnector } = await import(module("apps/daemon/dist/remote/connector.js"));
  const { RemoteOutbox } = await import(module("apps/daemon/dist/remote/outbox.js"));
  const { PlatformClient } = await import(module("apps/daemon/dist/remote/platform.js"));
  const { ControlDatabase } = await import(module("apps/daemon/dist/daemon/persistence.js"));
  const { WebSocketServer } = await import(wsModuleUrl());
  const clock = { time: 1796210000000, now() {
    return this.time;
  }, setTimeout: (fn, delay) => setTimeout(fn, delay), clearTimeout: (handle) => clearTimeout(handle) };
  const initial = clock.now();
  const host = { id: randomUUID(), teamId: randomUUID(), userId: randomUUID() };
  const session = randomUUID(), commandId = "01a00000-0000-7000-8000-000000000001";
  const row = { id: session, root: session, cwd: "/test/project", title: "Build check", state: "open", residency: "warm", run: { state: "running", id: "run-1" }, revision: 7, updatedAt: initial };
  const snapshot = { ...row, history: { entries: [] }, model: { provider: "offline", id: "fixture" }, thinking: "off", interactions: [], children: [], tools: [], queue: [] };
  const pat = `fln_pat_${randomBytes(24).toString("hex")}`, key = `sb_publishable_${randomBytes(16).toString("hex")}`, deviceCode = randomBytes(32).toString("hex");
  const d = randomBytes(32);
  const curve = createECDH('prime256v1');
  curve.setPrivateKey(d);
  const point = curve.getPublicKey();
  const privateKey = createPrivateKey({ format: 'jwk', key: {
    kty: 'EC', crv: 'P-256', d: d.toString('base64url'),
    x: point.subarray(1, 33).toString('base64url'), y: point.subarray(33).toString('base64url'),
  } });
  const publicKey = createPublicKey(privateKey);
  const httpLog = [], wsLog = [], submitted = [], outbox = [];
  let phase = "pair", tokenCount = 0, origin, seq = 0, claim = false, failComplete = true, secret, installId, socketNo = 0, ready = 0, current;
  const firstPublish = Promise.withResolvers();
  const replayComplete = Promise.withResolvers();
  const jwt = () => {
    const iat = Math.trunc(clock.now() / 1_000), claims = { iss: origin, aud: "authenticated", role: "authenticated", sub: host.id, iat, exp: iat + 900, felan: { kind: "host", host_id: host.id, team_id: host.teamId, user_id: host.userId } };
    const encode = (x) => Buffer.from(JSON.stringify(x)).toString("base64url");
    const value = `${encode({ alg: "ES256", typ: "JWT", kid: `test-${++tokenCount}` })}.${encode(claims)}`;
    return `${value}.${sign("sha256", Buffer.from(value), { key: privateKey, dsaEncoding: "ieee-p1363" }).toString("base64url")}`;
  };
  const command = { id: commandId, host_id: host.id, session_id: session, requester_user_id: host.userId, op: "cancel", params: { runId: "run-1" }, state: "claimed", created_at: initial, expires_at: initial + 600_000, claimed_at: initial };
  server = http.createServer(async (req, res) => {
    try {
      const parts = [];
      for await (const part of req) parts.push(part);
      const request = Buffer.concat(parts).toString();
      const path = req.url;
      let body, status = 200;
      switch (path) {
        case "/api/v1/hosts/pairings":
          installId = JSON.parse(request).installId;
          body = { deviceCode, userCode: "BCDF-GHJK", verificationUri: `${origin}/pair`, verificationUriComplete: `${origin}/pair?code=BCDF-GHJK`, interval: 1, expiresAt: initial + 600_000 };
          break;
        case "/api/v1/hosts/pairings/poll":
          body = { credential: pat, host };
          break;
        case "/api/v1/hosts/token":
          assert.equal(req.headers.authorization, `Bearer ${pat}`);
          body = { token: jwt(), expiresAt: clock.time + 900_000, refreshAt: clock.time + 60_000, host, supabase: { url: origin, publishableKey: key } };
          break;
        case "/rest/v1/rpc/host_register":
        case "/rest/v1/rpc/host_heartbeat":
          body = null;
          break;
        case "/rest/v1/rpc/publish_session_events":
          outbox.push(db.outbox(session));
          seq = Math.max(seq, JSON.parse(request).p_events.at(-1)?.seq ?? 0);
          body = seq;
          break;
        case "/rest/v1/rpc/claim_session_commands":
          body = claim ? [command] : [];
          break;
        case "/rest/v1/rpc/complete_session_command":
          if (failComplete) {
            status = 503;
            body = { message: "offline" };
          } else {
            claim = false;
            body = null;
          }
          break;
        default:
          throw Error(`unexpected RPC ${path}`);
      }
      if (path.startsWith("/rest/")) {
        const [a, b, c] = req.headers.authorization.slice(7).split(".");
        assert.equal(JSON.parse(Buffer.from(a, "base64url")).alg, "ES256");
        assert(verify("sha256", Buffer.from(`${a}.${b}`), { key: publicKey, dsaEncoding: "ieee-p1363" }, Buffer.from(c, "base64url")));
        const claims = JSON.parse(Buffer.from(b, "base64url"));
        assert.equal(claims.exp - claims.iat, 900);
      }
      httpLog.push({ phase, now: clock.time, method: req.method, path, headers: Object.fromEntries(["authorization", "apikey", "content-type", "content-profile", "x-client-info"].filter((k) => req.headers[k]).map((k) => [k, req.headers[k]])), request, status, response: body });
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
      if (path.endsWith("/publish_session_events")) firstPublish.resolve();
      if (phase === "restart" && path.endsWith("/complete_session_command")) replayComplete.resolve();
    } catch (e) {
      res.destroy();
      throw e;
    }
  });
  ws = new WebSocketServer({ server });
  ws.on("connection", (socket, req) => {
    const n = ++socketNo;
    wsLog.push({ phase, n, upgrade: req.url });
    current = socket;
    socket.on("message", async (raw) => {
      const frame = JSON.parse(String(raw));
      wsLog.push({ phase, n, out: frame });
      const [j, r, t, e] = frame;
      if (e === "phx_join" || e === "phx_leave" || e === "heartbeat") {
        if (e === "phx_join" && phase === "pair") await firstPublish.promise;
        if (e === "phx_join" && phase === "restart") await replayComplete.promise;
        const reply = [j, r, t, "phx_reply", { status: "ok", response: {} }];
        wsLog.push({ phase, n, in: reply });
        socket.send(JSON.stringify(reply));
        if (e === "phx_join") ready++;
      }
    });
  });
  await new Promise((r, fail) => server.once('error', fail).listen(43861, "127.0.0.1", r));
  origin = `http://127.0.0.1:${server.address().port}`;
  const cfg = { name: "Test host", daemonVersion: "0.0.0-test" };
  const owner = { assertCurrent() {
  }, assertOwnsPath(path) {
    const dir = resolve(path);
    assert(dir === root || dir.startsWith(root + "/"));
    return dir;
  }, watchPath: () => () => {
  }, target: { kind: "isolated", rootSet: [root], agentDir: process.env.FELAN_AGENT_DIR, principal: { uid: process.getuid?.() } } };
  const projection = { snapshot: () => snapshot, skills: () => [], presentations: () => [] };
  const registry = { list: () => [row], observe: () => () => {
  }, binding: () => true, taskSnapshot: () => void 0, processes: { list: () => [] }, projection: () => projection, options: { store: { findSessionMetadata: (id) => id === session ? row : void 0 } } };
  const submitResponse = { v: 1, re: commandId, outcome: "accepted", result: {} };
  const open = () => {
    db = new ControlDatabase(owner, join(root, "runtime", "control"));
    connector = new RemoteConnector({ owner, database: db, registry, connect: (source) => PlatformClient.connect(source, { realtime: { baseMs: 30_000, capMs: 30_000, random: () => 1 } }), server: { hasRemoteRequest: () => false, submitRemote: async (request, remote) => {
      submitted.push({ request, remote });
      return submitResponse;
    } }, secretStorage: { read: async () => secret, write: async (_n, _k, v) => {
      secret = v;
    }, remove: async () => {
      secret = void 0;
    } }, remote: { share: "all", projects: [] }, apiUrl: origin, clock, ...cfg });
    connector.start();
  };
  const until = async (test) => {
    const end = Date.now() + 12_000;
    while (!test()) {
      if (Date.now() > end) throw Error(`timeout at ${phase}: ${JSON.stringify(connector?.status())}, HTTP ${httpLog.map((x) => x.path)}, WS ${wsLog.map((x) => x.upgrade ?? x.out?.[3] ?? x.in?.[3])}`);
      await sleep(5);
    }
  };
  open();
  await connector.configure({ action: "login", apiUrl: origin });
  await until(() => ready === 1 && seq > 0 && db.outbox(session).length === 0 && httpLog.filter((x) => x.path.endsWith("claim_session_commands")).length >= 2);
  const published = db.records("session");
  const cursors = db.records("outbox_cursor");
  phase = "refresh";
  clock.time += 60_000;
  const notify = () => {
    const frame = [null, null, `realtime:host:${host.id}`, "broadcast", { type: "broadcast", event: "command", payload: { id: commandId, op: "cancel" } }];
    wsLog.push({ phase, n: socketNo, in: frame });
    current.send(JSON.stringify(frame));
  };
  notify();
  await until(() => tokenCount === 2 && httpLog.some((x) => x.phase === phase && x.path.endsWith("claim_session_commands")));
  phase = "reconnect";
  current.close(1012, "restart");
  await until(() => ready >= 2 && httpLog.some((x) => x.phase === phase && x.path.endsWith("claim_session_commands")));
  phase = "command";
  claim = true;
  notify();
  await until(() => httpLog.some((x) => x.path.endsWith("complete_session_command")));
  const journal = db.records("command");
  assert.equal(journal.length, 1);
  await connector.stop();
  await until(() => ws.clients.size === 0);
  db.close();
  connector = void 0;
  db = void 0;
  phase = "restart";
  failComplete = false;
  open();
  await until(() => !claim && db.records("command").length === 0 && httpLog.filter((x) => x.phase === phase && x.path.endsWith("claim_session_commands")).length >= 2);
  await connector.stop();
  await until(() => ws.clients.size === 0);
  assert.equal(submitted.length, 1);
  const historyId = randomUUID();
  const history = new RemoteOutbox(db);
  const items = [1, 2, 3].map((n) => ({ rev: n, occurredAt: initial + n, change: { type: "metadata.updated", title: `edit ${n}`, state: "open", residency: "warm" } }));
  const ordered = [];
  const checkpoint = () => {
    ordered.push({ pending: history.pending(historyId), rows: db.outbox(historyId), cursor: db.record("outbox_cursor", historyId) });
  };
  history.initialize(historyId, items.slice(0, 1));
  history.append(historyId, items.slice(1));
  checkpoint();
  history.acknowledge(historyId, 1);
  checkpoint();
  history.fastForward(historyId, 100);
  checkpoint();
  history.acknowledge(historyId, 102);
  checkpoint();
  history.drop(historyId);
  checkpoint();
  const ordering = { id: historyId, items, ordered };
  const output = { outbox, ordering, origin, initial, config: cfg, installId, host, session, row, snapshot, resources: { processes: [], skills: [] }, command, submitResponse, testPublicKey: publicKey.export({ format: "jwk" }), http: httpLog, realtime: wsLog, submitted, published, cursors, journal };
  writeFileSync(new URL("fixtures/exchange.json", import.meta.url), JSON.stringify(output, null, 2) + "\n");
  console.log(`Recorded ${httpLog.length} HTTP requests, ${socketNo} sockets, ${submitted.length} admission.`);
} finally {
  await connector?.stop();
  db?.close();
  for (const socket of ws?.clients ?? []) socket.terminate();
  ws?.close();
  server?.closeAllConnections();
  if (server?.listening) await new Promise((r) => server.close(r));
  rmSync(root, { recursive: true, force: true });
}
await import("./generate-gaps.mjs");
