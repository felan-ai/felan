import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';

const root = await mkdtemp('/tmp/felan-browser-environment-');
const file = new URL('./environment.json', import.meta.url);
const saved = process.env;
try {
  const dirs = { HOME: join(root, 'home'), FELAN_AGENT_DIR: join(root, 'agent'), TMPDIR: join(root, 'tmp') };
  await Promise.all(Object.values(dirs).map(path => mkdir(path)));
  process.env = { ...dirs, ...offlineEnvironment(root) };
  const { assertAgentBrowserEnvironment } = await import('../../../../original/apps/felan/dist/providers/browser/chrome-devtools.js');
  const inputs = [
    ['unset', {}],
    ['empty', { AGENT_BROWSER_IDLE_TIMEOUT_MS: '' }],
    ['zero', { AGENT_BROWSER_IDLE_TIMEOUT_MS: '0' }],
    ['explicit', { AGENT_BROWSER_IDLE_TIMEOUT_MS: '120000' }],
    ['other', { AGENT_BROWSER_PROFILE: 'private' }],
    ['mixed-timeout', { Agent_Browser_Idle_Timeout_Ms: '0' }],
    ['mixed-other', { Agent_Browser_Profile: '' }],
  ];
  const cases = [];
  for (const [name, input] of inputs) {
    process.env = { ...dirs, PATH: process.env.PATH, FELAN_DEPENDENCY_INSTALLS: 'deny', ...input };
    const { initializeLocalDaemonProcess } = await import(`../../../../original/apps/felan/dist/providers/process-bootstrap.js?case=${name}`);
    await initializeLocalDaemonProcess(dirs.FELAN_AGENT_DIR, async () => ({
      DEFAULT_HTTP_IDLE_TIMEOUT_MS: 300000,
      applyHttpProxySettings() {}, configureHttpDispatcher() {},
      parseHttpIdleTimeoutMs() { return undefined; },
    }));
    let error = null;
    try { assertAgentBrowserEnvironment(); } catch (e) { error = e.message; }
    const child = spawnSync('/usr/bin/printenv', ['AGENT_BROWSER_IDLE_TIMEOUT_MS'], { encoding: 'utf8' });
    if (child.status !== 0) throw Error(child.stderr);
    const overlay = spawnSync('/usr/bin/printenv', ['AGENT_BROWSER_IDLE_TIMEOUT_MS'], {
      encoding: 'utf8', env: { ...process.env, AGENT_BROWSER_IDLE_TIMEOUT_MS: '0' },
    });
    if (overlay.status !== 0) throw Error(overlay.stderr);
    cases.push({ name, input, timeout: child.stdout, overlay: overlay.stdout, error });
  }
  const text = JSON.stringify(cases, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, text);
  else if (await readFile(file, 'utf8') !== text) throw Error('Stale browser environment fixture');
  console.log(`${cases.length} browser environment cases ${process.argv.includes('--write') ? 'recorded' : 'matched'}`);
} finally {
  process.env = saved;
  await rm(root, { recursive: true, force: true });
}
