import { access, mkdir, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const packages = new URL('../../../../packages/agent-core/node_modules/@earendil-works/', import.meta.url);
export const ai = new URL('pi-ai/dist/', packages);
export const core = new URL('pi-coding-agent/dist/core/', packages);

export async function inReferenceEnvironment(run) {
  try {
    await access(new URL('providers/all.js', ai));
    await access(new URL('model-config.js', core));
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    console.error('Skipping catalog oracle: the installed Pi dist is missing.');
    process.exitCode = 77;
    return;
  }
  const dir = await mkdtemp(join(process.platform === 'win32' ? tmpdir() : '/tmp', 'felan-catalog-'));
  try {
    const agent = join(dir, 'agent');
    await mkdir(agent);
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, {
      HOME: dir, USERPROFILE: dir, TMPDIR: dir, FELAN_AGENT_DIR: agent,
      PI_CODING_AGENT_DIR: agent, PI_OFFLINE: '1',
    });
    await run(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}
