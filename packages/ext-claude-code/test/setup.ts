import { mkdirSync, mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, beforeEach, expect } from 'vitest';
import { setBridgeAgentDir } from '../src/bridge/log-paths.js';

const root = mkdtempSync(join(tmpdir(), 'felan-claude-bridge-test-'));
const agentDir = join(root, 'agent');
const bin = join(root, 'bin');
mkdirSync(bin);
if (process.platform !== 'win32') symlinkSync(process.execPath, join(bin, 'node'));
const originalPath = process.env.PATH;
process.env.PATH = bin;
process.env.HOME = root;
process.env.USERPROFILE = root;
process.env.FELAN_HOME = join(root, '.felan');
process.env.PI_CODING_AGENT_DIR = agentDir;
process.env.PI_CODING_AGENT_SESSION_DIR = join(root, 'sessions');
process.env.CLAUDE_CONFIG_DIR = join(root, 'claude');
process.env.CLAUDE_BRIDGE_DEBUG_PATH = join(root, 'claude-bridge.log');
delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
delete process.env.CLAUDE_BRIDGE_DEBUG;
setBridgeAgentDir(agentDir);
const upstream = expect.getState().testPath?.includes('/upstream/');

beforeEach(async () => {
  if (!upstream) return;
  const { __test } = await import('../src/bridge/index.js');
  __test.resetSharedSession();
  __test.setQuery(() => { throw new Error('Unexpected Claude Code query: inject a test query first'); });
});
afterAll(() => {
  if (originalPath === undefined) delete process.env.PATH;
  else process.env.PATH = originalPath;
  rmSync(root, { recursive: true, force: true });
});
