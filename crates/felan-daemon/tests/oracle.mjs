import { PassThrough } from 'node:stream';
import { registerHooks } from 'node:module';
import { basename, join } from 'node:path';
import { mkdirSync, realpathSync, renameSync, writeFileSync, rmSync, lstatSync, readFileSync } from 'node:fs';
import { pathToFileURL, fileURLToPath } from 'node:url';
if (!basename(process.argv[2] ?? '').startsWith('c3-oracle-') || !['/tmp', '/private/tmp'].includes(join(process.argv[2], '..')))
    throw Error('Expected disposable /tmp fixture');
const root = realpathSync(process.argv[2]);
if (!basename(root).startsWith('c3-oracle-') || realpathSync(join(root, '..')) !== realpathSync('/tmp') || process.env.HOME !== join(root, 'home') || process.env.FELAN_AGENT_DIR !== join(root, 'rt/agent'))
    throw Error('Expected disposable oracle fixture');
const coordinator = join(root, 'coordinator');
const source = pathToFileURL(realpathSync(fileURLToPath(new URL('../../../original/apps/daemon/dist/daemon/target.js', import.meta.url)))).href;
registerHooks({ load(url, context, next) {
        const result = next(url, context);
        if (url !== source)
            return result;
        const code = String(result.source), start = code.indexOf('export function realAccountLocation() {'), end = code.indexOf('export function resolveDaemonTarget(target) {');
        if (start < 0 || end <= start)
            throw Error('Cannot substitute isolated account coordinator');
        return { ...result, source: code.slice(0, start) + `export function realAccountLocation() { return {uid:process.getuid(),principal:String(process.getuid()),home:process.env.HOME,directory:${JSON.stringify(coordinator)}}; }\n` + code.slice(end) };
    } });
const { realAccountLocation, resolveDaemonTarget } = await import(source);
if (realAccountLocation().directory !== coordinator)
    throw Error('Missing fixture coordinator');
const { acquireDaemonOwnership, namespaceLockName } = await import(new URL('ownership.js', source));
const { connectUnix, socketPathLimit } = await import(new URL('native-ownership.js', source));
const { listenLocalIpc, connectLocalIpc, serveReadiness, probeDaemon, readControlFrame } = await import(new URL('ipc.js', source));
const { acquireLocalFileLock } = await import(new URL('../lock.js', source));
const { OrderedAdmission, AdmissionWithdrawn, diagnosticMessage } = await import(new URL('admission.js', source));
const { DaemonControlStore } = await import(new URL('control-store.js', source));
const target = { kind: 'isolated', namespaceId: 'test', directory: join(root, 'rt'), storeRoots: [join(root, 'rt')] };
const out = {};
const code = async (fn) => { try {
    await fn();
    return null;
}
catch (e) {
    return e.code;
} };
const o = await acquireDaemonOwnership(target);
try {
    out.lockName = namespaceLockName(o.target);
    out.principal = o.target.principal === String(process.getuid());
    out.ownedRoots = o.identity.rootSet.map(p => p.slice(root.length));
    out.namespaceBusy = await code(() => acquireDaemonOwnership(target));
    out.rootConflict = await code(() => acquireDaemonOwnership({ ...target, namespaceId: 'other' }));
    out.long = await code(() => resolveDaemonTarget({ ...target, storeRoots: [], directory: join(root, 'x'.repeat(socketPathLimit())) }));
    out.runtimeMode = lstatSync(o.target.runtimeDirectory).mode & 0o777;
    out.noSocket = await code(() => connectUnix(o.target.endpoint, o.target.uid));
    const l = await listenLocalIpc(o, s => serveReadiness(o, 'stub', s));
    try {
        out.socketMode = lstatSync(o.target.endpoint).mode & 0o777;
        const ready = await probeDaemon(o.target, o.identity);
        out.ready = ready.state;
        ready.re = 'probe';
        ready.identity.instanceId = 'instance';
        ready.identity.agentDir = ready.identity.agentDir.slice(root.length);
        ready.identity.rootSet = ready.identity.rootSet.map(p => p.slice(root.length));
        out.receipt = ready;
        const peer = await connectLocalIpc(o.target);
        try {
            peer.write(['first','second'].map(id=>JSON.stringify({control:1,id,op:'host.status',params:{expected:o.identity}})+'\n').join(''));
            const chunks = [];
            for await (const chunk of peer) chunks.push(chunk);
            out.coalesced = Buffer.concat(chunks).toString('utf8').trim().split('\n').filter(Boolean).map(s=>JSON.parse(s).re);
        } finally {peer.destroy();}
        out.controlErrors = [];
        for (const data of ['bad\n', JSON.stringify(ready)+'\n'+JSON.stringify(ready)+'\n', JSON.stringify(ready)+'\n'+' '.repeat(16384), null]) {
            const stream = new PassThrough();
            try {
                const read=readControlFrame(stream, data===null ? 10 : 2000);
                if (data!==null) stream.end(data);
                out.controlErrors.push(await code(()=>read));
            } finally {stream.destroy();}
        }
        out.live = await code(() => listenLocalIpc(o, () => { }));
        out.forged = await code(() => probeDaemon(o.target, { ...o.identity, namespaceId: 'other' }));
    }
    finally {
        l.close();
    }
    writeFileSync(o.target.endpoint, 'other');
    out.unsafe = await code(() => connectLocalIpc(o.target));
    rmSync(o.target.endpoint);
    const t = join(target.directory, 'local');
    writeFileSync(t, '');
    const lock = await acquireLocalFileLock(t, { stale: 2000, update: 1000 });
    out.localBusy = await code(() => acquireLocalFileLock(t));
    renameSync(t + '.lock', t + '.old');
    mkdirSync(t + '.lock');
    await new Promise(r => setTimeout(r, 1400));
    out.compromised = await code(() => lock.throwIfCompromised());
    await lock.release();
    const now = 1800000000000;
    const store = new DaemonControlStore(o, { now: () => now });
    try {
        for (const id of ['s', 'other'])
            store.createSession({ id, root: id, cwd: target.directory, piPath: join(target.directory, id + '.jsonl'), state: 'open', residency: 'warm', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: '' });
        const a = new OrderedAdmission(store, { maxPending: 3 });
        const request = (n, text = 'offline') => ({ v: 1, id: `01a3185c-5000-7000-8000-${String(n).padStart(12, '0')}`, op: 'prompt', session: 's', params: { text } });
        const accepted = id => ({ v: 1, re: id, outcome: 'accepted', result: { runId: 'run' } });
        const run = async (n, handler) => await a.submit(request(n), 'owner', handler);
        out.phases = [];
        out.accepted = await run(1, c => { out.phases.push(store.request(c.request.id).phase); return c.dispatch(() => { out.phases.push(store.request(c.request.id).phase); return { response: { ...accepted(c.request.id), ignored: true } }; }); });
        out.unwired = await run(2);
        out.withdrawn = await run(3, () => { throw new AdmissionWithdrawn(Object.assign(Error('Daemon is draining.'), { code: 'busy' })); });
        out.late = await run(4, c => c.dispatch(() => { throw Error('private'); }));
        out.noDispatch = await run(5, c => ({ response: accepted(c.request.id) }));
        out.badResult = await run(6, c => c.dispatch(() => ({ response: accepted('wrong') })));
        out.preFailure = await run(7, () => { throw Object.assign(Error('Readable\nfailure'), { code: 'request_conflict' }); });
        const retained = request(8);
        store.admit(retained, 'owner');
        out.retained = await a.submit(retained, 'owner');
        out.conflict = await code(() => a.submit(request(8, 'changed'), 'owner'));
        out.principalError = await code(() => a.submit(request(9), ''));
        out.invalidOp = await code(() => a.submit({ ...request(9), op: 'missing' }, 'owner'));
        const p = request(10);
        let release;
        const pending = new Promise(r => { release = r; });
        const first = a.submit(p, 'owner', c => c.dispatch(() => ({ response: pending })));
        const second = a.submit(request(11), 'owner', c => c.dispatch(() => ({ response: pending })));
        out.capacity = await code(() => a.submit(request(12), 'owner'));
        const dups = Array.from({ length: 3 }, () => a.submit(p, 'owner'));
        out.duplicateCapacity = await code(() => a.submit(p, 'owner'));
        release(accepted(p.id));
        await Promise.all([first, second, ...dups]);
        out.diagnostic = diagnosticMessage(Error('401 from provider: Authorization: Bearer abc.def apiKey="sk-live-1234567890abcdef" {"refresh_token": "r-secret-value"} ghp_abcdefghijklmnop'));
        out.jsonDiagnostic = diagnosticMessage(new SyntaxError('sensitive'));
        out.invalidLimits = (() => { try {
            new OrderedAdmission(store, { maxPending: 1 });
        }
        catch (e) {
            return e.message;
        } })();
    }
    finally {
        store.close();
    }
    const directory = join(o.target.agentDir, 'maintenance');
    let clock = now;
    const options = { directory, now: () => clock };
    const maintenance = new DaemonControlStore(o, options);
    try {
        maintenance.createSession({ id: 's', root: 's', cwd: target.directory, piPath: join(target.directory, 's.jsonl'), state: 'open', residency: 'warm', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: '' });
        maintenance.putResource({ id: 'expired', session: 's', root: 's', kind: 'detached', state: 'exited', updatedAt: 0 });
        clock += 604800001;
        const h = clock.toString(16).padStart(12, '0');
        const id = `${h.slice(0, 8)}-${h.slice(8)}-7000-8000-000000000033`;
        const req = { v: 1, id, op: 'prompt', session: 's', params: { text: 'offline' } };
        out.maintenance = { id };
        const a = new OrderedAdmission(maintenance, { dispatched: rev => { out.maintenance.dispatch = rev; } });
        out.maintenance.interrupt = await code(() => a.submit(req, 'owner', undefined, rev => {
            out.maintenance.pruned = rev;
            out.maintenance.resources = maintenance.resources().length;
            throw Object.assign(Error('reconnect'), { code: 'resync_required' });
        }));
        await a.submit(req, 'owner', cmd => cmd.dispatch(() => ({ response: { ...out.accepted, re: id } })), rev => { out.maintenance.retry = rev; });
        maintenance.project('s', [{ type: 'message', id: 'history', entryId: 'entry', state: 'observed' }]);
        const del = { v: 1, id: id.slice(0, -2) + '44', op: 'session.delete', session: 's', params: {} };
        maintenance.admit(del, 'owner');
        const removed = maintenance.markSessionDeleted(del.id);
        out.deleted = { id: del.id, at: removed.value.deletedAt, state: removed.value.state, residency: removed.value.residency, projections: removed.value.projections, revisions: removed.revisions };
        maintenance.finishRequest(del.id, { v: 1, re: del.id, outcome: 'accepted', result: {} });
        out.deleted.reopen = await code(() => maintenance.updateSession('s', { state: 'open' }));
    }
    finally {
        maintenance.close();
    }
    const reopened = new DaemonControlStore(o, options);
    try {
        reopened.recover();
        out.deleted.restored = reopened.session('s').deletedAt;
        clock += 604800001;
        reopened.compact();
        out.deleted.remaining = [reopened.snapshot().requests.length, reopened.snapshot().sessions.length];
    }
    finally {
        reopened.close();
    }
    out.faults = [];
    for (const boundary of ['before_commit', 'after_commit']) {
        for (const stage of [0, 1, 2]) {
            const directory = join(o.target.agentDir, `fault-${boundary}-${stage}`);
            let fail = false, effects = 0;
            const options = { directory, now: () => now, fault: at => { if (fail && at === boundary)
                    throw Error('synthetic disk failure'); } };
            const s = new DaemonControlStore(o, options);
            const req = { v: 1, id: out.accepted.re, op: 'prompt', session: 's', params: { text: 'offline' } };
            try {
                s.createSession({ id: 's', root: 's', cwd: target.directory, piPath: join(target.directory, 's.jsonl'), state: 'open', residency: 'warm', run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: '' });
                fail = stage === 0;
                const error = await code(() => new OrderedAdmission(s).submit(req, 'owner', cmd => {
                    if (stage === 1)
                        fail = true;
                    return cmd.dispatch(() => { effects++; fail = true; return { response: out.accepted }; });
                }));
                out.faults.push({ error, effects });
            }
            finally {
                s.close();
            }
            fail = false;
            const restored = new DaemonControlStore(o, options);
            try {
                restored.recover();
                out.faults.at(-1).retained = restored.request(req.id)?.response?.outcome ?? null;
            }
            finally {
                restored.close();
            }
        }
    }
    const f = join(target.directory, '.felan-store.lock');
    renameSync(f, f + '.old');
    out.fenced = await code(() => o.assertCurrent());
}
finally {
    await o.release();
}
out.ledgerAfterRelease = JSON.parse(readFileSync(join(coordinator, 'claims.json'), 'utf8'));
process.stdout.write(JSON.stringify(out, null, 2) + '\n');
