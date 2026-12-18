import { spawn } from 'node:child_process';
import { configField, defineExtensionConfig } from '@felan-ai/agent-core';
import { afterEach, expect, it } from 'vitest';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

it.each(['text', 'json'] as const)('resumes a configured session and sends its prompt before the headless %s process exits', async mode => {
  const definition = defineExtensionConfig({ id: 'prewalk', title: 'Fixture', fields: {
    restorePlanner: configField.boolean({ default: true, description: 'Fixture' }),
  } });
  const f = await acpDaemonFixture({ configDefinitions: [definition] });
  cleanups.push(() => f.dispose());
  const target = { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId, storeRoots: [f.directory] };
  const args = ['--daemon-runtime', f.directory, '--mode', mode, '--session', f.root.sessionId, '--prewalk-restore-planner=false', 'Say hello.'];
  const child = spawn(process.execPath, ['--input-type=module', '-e', `
    import { runCli } from ${JSON.stringify(new URL('../dist/cli-main.js', import.meta.url).href)};
    import { runLocalFelanHeadless } from ${JSON.stringify(new URL('../dist/headless.js', import.meta.url).href)};
    import { SessionClient } from ${JSON.stringify(new URL('../dist/client/client.js', import.meta.url).href)};
    process.exitCode = await runCli(${JSON.stringify(args)}, {
      launchHeadless: options => runLocalFelanHeadless({ ...options,
        createClient: settings => new SessionClient({ ...settings, target: ${JSON.stringify(target)}, expected: ${JSON.stringify(f.owner.identity)}, launch: undefined }),
      }),
    });
  `], { cwd: f.cwd, stdio: ['ignore', 'pipe', 'pipe'] });
  let stdout = ''; let stderr = ''; let finished = false;
  child.stdout.on('data', chunk => { stdout += chunk; });
  child.stderr.on('data', chunk => { stderr += chunk; });
  const exited = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve, reject) => {
    child.once('error', reject);
    child.once('close', (code, signal) => { finished = true; resolve({ code, signal }); });
  });
  cleanups.push(async () => {
    if (!finished) child.kill('SIGKILL');
    await exited;
  });
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const result = await Promise.race([exited, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(`Headless process did not exit. stdout=${stdout}\nstderr=${stderr}`)), 20_000);
    })]);
    expect(result, stderr).toEqual({ code: 0, signal: null });
  } finally { clearTimeout(timer); }
  expect(stderr).not.toContain('unsettled top-level await');
  expect(f.store.session(f.root.sessionId).profile?.extensionConfigOverrides).toEqual(expect.arrayContaining([
    expect.objectContaining({ extensionId: 'prewalk', values: { restorePlanner: false } }),
  ]));
  expect(f.registry.binding(f.root.sessionId)!.runtime.session.messages).toEqual(expect.arrayContaining([
    expect.objectContaining({ role: 'user', content: [{ type: 'text', text: 'Say hello.' }] }),
  ]));
  if (mode === 'text') expect(stdout).toBe('done\n');
  else expect(stdout.trim().split('\n').map(line => JSON.parse(line))).toContainEqual({ type: 'agent_settled', aborted: false });
}, 30_000);
